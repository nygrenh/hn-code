//! Fake provider, tools and actor port, plus a turn runner.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use agent::{
    BlockIndex, BlockKind, ChatMessage, ChatRequest, EffectSet, FinishReason, ModelCallRef,
    ModelEvent, ModelProvider, OutputKind, PolicySubject, ProviderCallId, ProviderCaps,
    ReasoningReplay, StaticToolRegistry, TokenUsage, Tool, ToolArgs, ToolContext, ToolDeadlines,
    ToolDescriptor, ToolName, ToolOutcome, ToolStatus as AgentToolStatus,
    re_exports::{
        BoxFuture, BoxStream, CancellationToken, CommandEnvironment, OutputSpool, OutputStream,
    },
};
use hn_code_turn_engine::{
    ApprovalCancel, ApprovalVerdict, AssembledContext, BlobTexts, ContextBudget, ContextInput,
    ContextReads, EnvironmentAnswer, Error, ErrorKind, ParentEnd, RequestModel, SummaryHold,
    SummaryText, TurnConfig, TurnConfigParts, TurnDelta, TurnFact, TurnPort, TurnPorts, TurnReport,
    TurnSpec, assemble, run_turn,
};
use session::{
    BlockRecord, BlockState, BranchTurn, ContentPlacement, ContextReader, ContextView,
    FailedAttempt, KeptText, MessageOrigin, MessageRecord, Policy, ReadStep, RootText, RootView,
    RoundRecord, RoundUsage, ThinkingRead, ToolCallRecord, ToolCallState, TurnOrigin, TurnRecord,
    TurnState, place_args,
    re_exports::{
        ApprovalId, ArgsContent, BlobDigest, BlobRef, BoundedText, Content, ContextRootId,
        EventSeq, FailureClass, ItemId, MediaType, MessageId, Mode, ProfileId, ReplayBody,
        ReplayContent, SessionId, Timestamp, ToolCallId, ToolStatus, TurnId, Usage,
    },
};

use crate::stubs::{MemorySpool, Ports};

pub const TURN: TurnId = TurnId::from_bytes([7; 16]);
pub const PROFILE: ProfileId = ProfileId::from_bytes([5; 16]);
pub const SESSION: SessionId = SessionId::from_bytes([1; 16]);

pub fn seq() -> EventSeq {
    EventSeq::new(1).expect("nonzero sequence")
}

pub fn text(value: &str) -> Content {
    Content::Inline(BoundedText::new(value).expect("inline text fits"))
}

pub fn turn_record(turn_id: TurnId) -> TurnRecord {
    TurnRecord {
        turn_id,
        item_id: ItemId::from_bytes(turn_id.into_bytes()),
        parent_turn_id: None,
        supersedes_turn_id: None,
        origin: TurnOrigin::New,
        depth: 0,
        state: TurnState::Running,
        profile_id: Some(PROFILE),
        provider_kind: BoundedText::new("fake").expect("fits"),
        model: BoundedText::new("fake-model").expect("fits"),
        mode: Mode::Agent,
        failure_class: None,
        ending_effects: None,
        store_manifest: None,
        seen_files: session::SeenFilesRecord::default(),
        rounds: 0,
        answered: false,
        usage: Usage::default(),
        active_ms: None,
        started_seq: seq(),
        finished_seq: None,
        started_at: Timestamp::from_unix_millis(0).expect("valid time"),
        finished_at: None,
        entry: session::ContextStart::default(),
        exit: session::ContextStart::default(),
        plan_id: None,
    }
}

pub fn message(
    turn_id: TurnId,
    origin: MessageOrigin,
    before_round: u32,
    body: &str,
) -> MessageRecord {
    MessageRecord {
        message_id: MessageId::from_bytes([before_round as u8 + 100; 16]),
        turn_id,
        item_id: ItemId::from_bytes(turn_id.into_bytes()),
        origin,
        before_round,
        content: text(body),
        attachments: Vec::new(),
        seq: seq(),
    }
}

/// What the first turn of a request says in agent mode.
pub const WORK_NOTE: &str = "[Note from the system: the mode is now \"Do the work\". You may \
                             change files and run commands. The user may be asked first.]";

/// `body` as the first message of a conversation in agent mode.
pub fn opened(body: &str) -> String {
    format!("{WORK_NOTE}\n\n{body}")
}

/// A turn with only its user message.
pub fn user_turn(turn_id: TurnId, body: &str) -> BranchTurn {
    BranchTurn {
        covered_rounds: 0,
        plan: None,
        turn: turn_record(turn_id),
        messages: vec![message(turn_id, MessageOrigin::User, 0, body)],
        blocks: Vec::new(),
        tool_calls: Vec::new(),
        rounds: Vec::new(),
    }
}

pub fn block(
    turn_id: TurnId,
    round: u32,
    ordinal: u32,
    kind: event_records::BlockKind,
    body: &str,
) -> BlockRecord {
    BlockRecord {
        block_id: session::re_exports::BlockId::from_bytes([ordinal as u8 + 50; 16]),
        turn_id,
        round,
        ordinal,
        kind,
        state: BlockState::Completed,
        partial: false,
        content: Some(text(body)),
        started_seq: seq(),
        ended_seq: None,
    }
}

pub fn tool_record(
    turn_id: TurnId,
    round: u32,
    ordinal: u32,
    call_id: &str,
    status: Option<ToolStatus>,
) -> ToolCallRecord {
    ToolCallRecord {
        tool_call_id: session::re_exports::ToolCallId::from_bytes([ordinal as u8 + 30; 16]),
        turn_id,
        round,
        origin: event_records::ToolOrigin::Model {
            ordinal,
            provider_call_id: BoundedText::new(call_id).expect("fits"),
        },
        tool_name: BoundedText::new("read").expect("fits"),
        effects: event_records::EffectSet::default(),
        args: ArgsContent::Inline(BoundedText::new("{}").expect("fits")),
        subject: event_records::ToolSubject::Delegated {
            short_description: event_records::BoundedText::default(),
        },
        args_digest: BlobDigest::of(b"{}"),
        args_size: 2,
        environment: None,
        deadline_class: None,
        deadline_ms: None,
        decision: session::ToolDecision::Delegated,
        state: if status.is_some() {
            ToolCallState::Completed
        } else {
            ToolCallState::Requested
        },
        status,
        exit_code: None,
        summary: status.map(|_| BoundedText::new("result text").expect("fits")),
        output: None,
        output_preview: None,
        output_truncated: false,
        diff: None,
        duration_ms: None,
        partial_effects: session::re_exports::Effects::None,
        child_digest: None,
        capture: None,
        result: None,
        store_manifest: None,
        requested_seq: seq(),
        started_seq: None,
        completed_seq: None,
    }
}

/// One scripted step of a provider stream.
#[derive(Clone, Debug)]
pub enum Step {
    Event(ModelEvent),
    Fail(agent::ErrorKind),
    /// Fails with the provider's own text attached as a source.
    FailWithDetail(agent::ErrorKind, &'static str),
    Sleep(Duration),
    Hang,
}

pub fn start(index: u32) -> Step {
    Step::Event(ModelEvent::BlockStart {
        index: BlockIndex::new(index),
        kind: BlockKind::Text,
    })
}

pub fn delta(index: u32, body: &str) -> Step {
    Step::Event(ModelEvent::TextDelta {
        index: BlockIndex::new(index),
        text: body.to_owned(),
    })
}

pub fn finish(reason: FinishReason) -> Step {
    Step::Event(ModelEvent::Finish { reason })
}

pub fn usage(input: u64) -> Step {
    Step::Event(ModelEvent::Usage(TokenUsage {
        input,
        output: 5,
        ..TokenUsage::default()
    }))
}

pub fn text_round(body: &str) -> Vec<Step> {
    vec![
        start(0),
        delta(0, body),
        usage(10),
        finish(FinishReason::EndTurn),
    ]
}

pub fn call_id(id: &str) -> ProviderCallId {
    ProviderCallId::try_new(id).expect("valid call id")
}

pub fn tool_steps(id: &str, name: &str, args: &str) -> Vec<Step> {
    vec![
        Step::Event(ModelEvent::ToolCallStart {
            call_id: call_id(id),
            name: ToolName::try_new(name).expect("valid name"),
        }),
        Step::Event(ModelEvent::ToolArgsDelta {
            call_id: call_id(id),
            json: args.to_owned(),
        }),
        Step::Event(ModelEvent::ToolCallEnd {
            call_id: call_id(id),
        }),
    ]
}

pub fn script_steps(id: &str, calls: &[(&str, &str)]) -> Vec<Step> {
    let source = serde_json::to_string(calls).expect("source");
    let args = serde_json::json!({"code": source}).to_string();
    tool_steps(id, "run_script", &args)
}

/// A script of exactly `bytes` bytes that calls nothing.
pub fn long_script(id: &str, bytes: usize) -> Vec<Step> {
    let line = "# \"é\" \\ line\n";
    let text = line.repeat(bytes / line.len());
    let code = format!("{text}{}", "#".repeat(bytes - text.len()));
    tool_steps(
        id,
        "run_script",
        &serde_json::json!({"code": code}).to_string(),
    )
}

pub fn tool_round(id: &str, name: &str) -> Vec<Step> {
    let mut steps = script_steps(id, &[(name, "{}")]);
    steps.push(finish(FinishReason::ToolUse));
    steps
}

/// Plays one script per call; the last script repeats.
pub struct FakeProvider {
    scripts: Mutex<VecDeque<Vec<Step>>>,
    last: Mutex<Vec<Step>>,
    pub requests: Mutex<Vec<ChatRequest>>,
    pub caps: ProviderCaps,
}

impl FakeProvider {
    pub fn new(scripts: Vec<Vec<Step>>) -> Self {
        Self {
            scripts: Mutex::new(scripts.into()),
            last: Mutex::new(Vec::new()),
            requests: Mutex::new(Vec::new()),
            caps: ProviderCaps {
                tool_calls: true,
                thinking: true,
                reasoning_replay: ReasoningReplay::NotRequired,
                replay_format: None,
            },
        }
    }

    pub fn requests(&self) -> Vec<ChatRequest> {
        self.requests.lock().expect("lock").clone()
    }
}

impl ModelProvider for FakeProvider {
    fn stream<'a>(
        &'a self,
        request: ChatRequest,
        _cancel: CancellationToken,
    ) -> BoxStream<'a, Result<ModelEvent, agent::Error>> {
        self.requests.lock().expect("lock").push(request);
        let steps = match self.scripts.lock().expect("lock").pop_front() {
            Some(steps) => {
                *self.last.lock().expect("lock") = steps.clone();
                steps
            }
            None => self.last.lock().expect("lock").clone(),
        };
        Box::pin(futures_util::stream::unfold(
            steps.into_iter(),
            |mut steps| async move {
                loop {
                    match steps.next()? {
                        Step::Event(event) => return Some((Ok(event), steps)),
                        Step::Fail(kind) => {
                            return Some((Err(agent::Error::new(kind, "provider failed")), steps));
                        }
                        Step::FailWithDetail(kind, text) => {
                            let detail = agent::ProviderDetail::sanitised(text)
                                .map(|detail| Box::new(detail) as error_base::BoxError);
                            let error =
                                agent::Error::new_with_source(kind, "provider failed", detail);
                            return Some((Err(error), steps));
                        }
                        Step::Sleep(duration) => tokio::time::sleep(duration).await,
                        Step::Hang => std::future::pending::<()>().await,
                    }
                }
            },
        ))
    }

    fn capabilities(&self) -> ProviderCaps {
        self.caps
    }
}

/// What a fake tool does when invoked.
#[derive(Clone, Debug)]
pub enum Behavior {
    Reply(&'static str),
    Hang,
    HonourCancel,
    Fail(agent::ErrorKind),
    /// Writes each chunk to the spool and the progress sink on stdout, then replies.
    Emit(Vec<Vec<u8>>),
    /// Waits for its context deadline and reports a timeout.
    HonourDeadline,
    SleepReply(Duration),
    /// Finishes after the delay and ignores cancellation.
    Stubborn(Duration),
    /// Replies with a typed text result of this many bytes.
    Bytes(usize),
}

pub struct FakeTool {
    descriptor: ToolDescriptor,
    behavior: Behavior,
    pub invoked: Mutex<Vec<usize>>,
    /// The deadline each invocation's context carried, measured at invocation.
    pub deadlines: Mutex<Vec<Duration>>,
    /// Whether each prepare and invocation had a read ledger.
    pub ledgers: Mutex<Vec<bool>>,
    port: Option<Arc<FakePort>>,
    subject: Option<PolicySubject>,
}

impl FakeTool {
    pub fn new(name: &str, effects: EffectSet, deadline: Duration, behavior: Behavior) -> Self {
        Self::with_max(name, effects, deadline, deadline, behavior)
    }

    /// A tool whose calls may ask for up to `max` through `{"timeout_secs":n}`.
    pub fn with_max(
        name: &str,
        effects: EffectSet,
        deadline: Duration,
        max: Duration,
        behavior: Behavior,
    ) -> Self {
        let descriptor = ToolDescriptor::try_new(
            ToolName::try_new(name).expect("valid name"),
            "a fake tool",
            "{\"type\":\"object\"}",
            effects,
            ToolDeadlines::try_new(deadline, max).expect("valid deadlines"),
            OutputKind::Text,
        )
        .expect("valid descriptor");
        Self {
            descriptor,
            behavior,
            invoked: Mutex::new(Vec::new()),
            deadlines: Mutex::new(Vec::new()),
            ledgers: Mutex::new(Vec::new()),
            port: None,
            subject: None,
        }
    }

    /// Records how many facts were committed when each invocation began.
    pub fn watching(mut self, port: Arc<FakePort>) -> Self {
        self.port = Some(port);
        self
    }

    /// Reports `subject` to policy for every call.
    pub fn with_subject(mut self, subject: PolicySubject) -> Self {
        self.subject = Some(subject);
        self
    }

    /// Replaces the input schema.
    pub fn with_schema(mut self, schema: &str) -> Self {
        let old = &self.descriptor;
        self.descriptor = ToolDescriptor::try_new(
            old.name().clone(),
            old.description(),
            schema,
            old.effects(),
            old.deadlines(),
            OutputKind::Text,
        )
        .expect("valid descriptor");
        self
    }

    pub fn invocations(&self) -> usize {
        self.invoked.lock().expect("lock").len()
    }
}

impl Tool for FakeTool {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.descriptor
    }

    fn invoke<'a>(
        &'a self,
        context: ToolContext<'a>,
        _args: ToolArgs,
    ) -> BoxFuture<'a, Result<ToolOutcome, agent::Error>> {
        let seen = self.port.as_ref().map_or(0, |port| port.facts().len());
        self.invoked.lock().expect("lock").push(seen);
        let ledger = context.ledger().is_some();
        self.ledgers.lock().expect("lock").push(ledger);
        let remaining = context
            .deadline()
            .saturating_duration_since(std::time::Instant::now());
        self.deadlines.lock().expect("lock").push(remaining);
        let behavior = self.behavior.clone();
        Box::pin(async move {
            let progress = context.progress();
            progress.output(OutputStream::Stdout, b"working");
            match behavior {
                Behavior::Reply(text) => Ok(ToolOutcome::new(AgentToolStatus::Ok, text)),
                Behavior::Hang => std::future::pending().await,
                Behavior::HonourCancel => {
                    context.cancellation().cancelled().await;
                    Ok(ToolOutcome::new(AgentToolStatus::Cancelled, "cancelled"))
                }
                Behavior::Fail(kind) => Err(agent::Error::new(kind, "tool port failed")),
                Behavior::Emit(chunks) => {
                    for chunk in chunks {
                        context.spool().append(chunk.clone()).await.expect("spool");
                        progress.output(OutputStream::Stdout, &chunk);
                    }
                    Ok(ToolOutcome::new(AgentToolStatus::Ok, "emitted"))
                }
                Behavior::SleepReply(delay) => {
                    tokio::select! {
                        () = tokio::time::sleep(delay) => Ok(ToolOutcome::new(AgentToolStatus::Ok, "finished")),
                        () = context.cancellation().cancelled() => Ok(ToolOutcome::new(AgentToolStatus::Cancelled, "cancelled")),
                    }
                }
                Behavior::Stubborn(delay) => {
                    tokio::time::sleep(delay).await;
                    Ok(ToolOutcome::new(AgentToolStatus::Ok, "finished"))
                }
                Behavior::Bytes(size) => {
                    let result = agent::ScriptResult::new(agent::Truncation::Complete)
                        .with_text("x".repeat(size))?;
                    Ok(ToolOutcome::new(AgentToolStatus::Ok, "bytes").with_result(result))
                }
                Behavior::HonourDeadline => {
                    tokio::time::sleep(remaining).await;
                    Ok(ToolOutcome::new(AgentToolStatus::TimedOut, "timed out"))
                }
            }
        })
    }

    /// Rewrites `{"spelled":…}` arguments with a diff and refuses `{"refused":…}` ones.
    fn prepare<'a>(
        &'a self,
        ports: agent::ToolPorts<'a>,
        args: ToolArgs,
    ) -> BoxFuture<'a, Result<agent::Prepared, agent::Error>> {
        let ledger = ports.ledger.is_some();
        self.ledgers.lock().expect("lock").push(ledger);
        Box::pin(async move {
            if args.as_str().contains("refused") {
                let kind = agent::ErrorKind::InvalidRequest;
                return Err(agent::Error::new(kind, "no such folder"));
            }
            if args.as_str().contains("spelled") {
                return Ok(agent::Prepared {
                    args: ToolArgs::try_new("{}")?,
                    diff: Some(new_file()),
                });
            }
            Ok(agent::Prepared::from(args))
        })
    }

    fn policy_subject(&self, _args: &ToolArgs) -> PolicySubject {
        self.subject.clone().unwrap_or_default()
    }

    fn requested_deadline(&self, args: &ToolArgs) -> Option<Duration> {
        let secs = args
            .as_str()
            .strip_prefix("{\"timeout_secs\":")?
            .strip_suffix('}')?
            .parse()
            .ok()?;
        Some(Duration::from_secs(secs).min(self.descriptor.deadlines().max_deadline()))
    }
}

/// A steer item that becomes visible at a boundary.
pub struct Steer {
    pub item: ItemId,
    pub from_round: u32,
    pub text: &'static str,
}

#[derive(Default)]
pub struct PortState {
    /// How long each round waits for its model.
    pub model_wait: Duration,
    pub facts: Vec<TurnFact>,
    pub deltas: Vec<TurnDelta>,
    pub older: Vec<BranchTurn>,
    pub current: Option<BranchTurn>,
    pub steer: Vec<Steer>,
    pub steer_after_native_start: Option<Steer>,
    pub steer_after_script_start: Option<Steer>,
    pub boundaries: Vec<u32>,
    pub approval: Option<(Duration, ApprovalVerdict)>,
    /// Verdicts by tool name; they win over `approval`.
    pub tool_approvals: HashMap<&'static str, (Duration, ApprovalVerdict)>,
    /// Approvals the engine resolved.
    pub cancelled_approvals: HashMap<ApprovalId, ApprovalCancel>,
    /// Durable child requests in flight now, and the most ever.
    pub requests_in_flight: (usize, usize),
    /// What `parent_end` answers for a turn; the engine reads the view for others.
    pub parent_ends: HashMap<TurnId, hn_code_turn_engine::ParentEnd>,
    /// Whether scripts have files and a ledger.
    pub script_files: bool,
    /// The turns `parent_end` was asked about.
    pub parents_read: Vec<TurnId>,
    /// How long `ApprovalRequested` takes to commit.
    pub approval_commit_delay: Duration,
    /// Approvals awaited, in order.
    pub approvals: Vec<ApprovalId>,
    /// Replaces the policy once an approval is answered, as `remember` would.
    pub remember: Option<Policy>,
    /// The context root in effect.
    pub root: Option<RootView>,
    /// A root made before this round of the turn.
    pub root_before: Option<(u32, RootView)>,
    /// The root of every context read.
    pub roots_read: Vec<Option<ContextRootId>>,
    /// The newest automatic summary that failed.
    pub failed_summary: Option<FailedAttempt>,
    /// Arrives while a summary is written.
    pub steer_during_summary: Option<Steer>,
    /// What the turn waited for and gave back, in order.
    pub waits: Vec<&'static str>,
    pub fail_commit: Option<fn(&TurnFact) -> bool>,
    pub busy: Option<ErrorKind>,
    /// Spools opened, by call, with what each received.
    pub spools: Vec<(ToolCallId, MemorySpool)>,
    pub fail_spool: bool,
    /// Blob contents `read_blob` serves; a missing digest reads as `None`.
    pub blobs: Vec<(BlobDigest, Vec<u8>)>,
    /// Each `read_blob` call's byte limit.
    pub blob_reads: Vec<usize>,
    pub fail_blob: bool,
    /// What `command_environment` answers; the baseline when `None`.
    pub environment: Option<EnvironmentAnswer>,
    /// How often it was asked.
    pub environments_asked: usize,
    /// Whether the turn gave its slot back, and how often it did.
    pub slot_free: bool,
    pub slot_returns: usize,
    /// How long the turn stands in line to get its slot again.
    pub slot_delay: Duration,
}

/// Plays the actor: commits facts into an in-memory current turn.
pub struct FakePort {
    pub state: Mutex<PortState>,
    pub policy: Mutex<Policy>,
}

impl FakePort {
    pub fn new(user: &str) -> Self {
        Self::with_mode(user, Mode::Agent)
    }

    pub fn with_mode(user: &str, mode: Mode) -> Self {
        let state = PortState {
            current: Some(user_turn(TURN, user)),
            ..PortState::default()
        };
        Self {
            state: Mutex::new(state),
            policy: Mutex::new(Policy::new(mode, None)),
        }
    }

    pub fn with_policy(user: &str, policy: Policy) -> Self {
        let port = Self::new(user);
        *port.policy.lock().expect("lock") = policy;
        port
    }

    pub fn edit(&self, change: impl FnOnce(&mut PortState)) {
        change(&mut self.state.lock().expect("lock"));
    }

    pub fn facts(&self) -> Vec<TurnFact> {
        self.state.lock().expect("lock").facts.clone()
    }

    pub fn deltas(&self) -> Vec<TurnDelta> {
        self.state.lock().expect("lock").deltas.clone()
    }

    /// Makes the root of a summary, as the store does.
    fn root_of(state: &PortState, summary: &SummaryText) -> RootView {
        let turns = state.older.iter().chain(&state.current);
        let messages = turns.flat_map(|turn| &turn.messages);
        let kept = summary.kept.iter().filter_map(|kept| {
            let mut messages = messages.clone();
            let message = messages.find(|message| message.message_id == kept.message)?;
            Some(KeptText {
                message: message.clone(),
                kept_bytes: kept.kept_bytes,
            })
        });
        let number = state
            .root
            .as_ref()
            .map_or(100, |root| root.id.as_bytes()[0] + 1);
        RootView {
            id: ContextRootId::from_bytes([number; 16]),
            anchor: summary.anchor,
            text: RootText::Summary {
                text: text(&summary.text),
                carried_plan: None,
            },
            kept: kept.collect(),
        }
    }

    fn apply(state: &mut PortState, fact: &TurnFact) {
        match fact {
            TurnFact::SummaryStarted(_) => state.steer.extend(state.steer_during_summary.take()),
            TurnFact::SummaryEnded { result, .. } => match &**result {
                Ok(summary) => {
                    state.root = Some(Self::root_of(state, summary));
                    state.failed_summary = None;
                }
                Err(_) => {
                    let started = state.facts.iter().rev().find_map(|fact| match fact {
                        TurnFact::SummaryStarted(start) => Some(start.tokens_before),
                        _ => None,
                    });
                    state.failed_summary = Some(FailedAttempt {
                        profile_id: PROFILE,
                        model: turn_record(TURN).model,
                        tokens: started.expect("a started summary"),
                    });
                }
            },
            _ => {}
        }
        let Some(current) = state.current.as_mut() else {
            return;
        };
        match fact {
            TurnFact::BlockStarted {
                block,
                round,
                ordinal,
                kind,
            } => current.blocks.push(BlockRecord {
                block_id: *block,
                turn_id: TURN,
                round: *round,
                ordinal: *ordinal,
                kind: *kind,
                state: BlockState::Open,
                partial: false,
                content: None,
                started_seq: seq(),
                ended_seq: None,
            }),
            TurnFact::BlockCompleted { block, text: body } => {
                if let Some(record) = current.blocks.iter_mut().find(|b| b.block_id == *block) {
                    record.state = BlockState::Completed;
                    record.content = Some(Content::Inline(BoundedText::truncated(body)));
                }
            }
            TurnFact::ToolCallRequested {
                tool_call,
                round,
                origin,
                subject,
                tool_name,
                effects,
                args,
                decision,
                environment,
            } => {
                let stored = match place_args(args.as_str()) {
                    ContentPlacement::Inline(stored) => stored,
                    ContentPlacement::NeedsBlob { preview } => {
                        let bytes = args.as_str().as_bytes().to_vec();
                        let blob = BlobRef {
                            digest: BlobDigest::of(&bytes),
                            size: bytes.len() as u64,
                            media_type: MediaType::new("text/plain").expect("media type"),
                        };
                        state.blobs.push((blob.digest, bytes));
                        ArgsContent::Blob { blob, preview }
                    }
                };
                current.tool_calls.push(ToolCallRecord {
                    tool_call_id: *tool_call,
                    turn_id: TURN,
                    round: *round,
                    origin: origin.clone(),
                    tool_name: BoundedText::new(tool_name.as_str()).expect("fits"),
                    effects: *effects,
                    args: stored,
                    subject: subject.clone(),
                    args_digest: BlobDigest::of(args.as_str().as_bytes()),
                    args_size: args.as_str().len() as u64,
                    environment: *environment,
                    deadline_class: None,
                    deadline_ms: None,
                    decision: *decision,
                    state: ToolCallState::Requested,
                    status: None,
                    exit_code: None,
                    summary: None,
                    output: None,
                    output_preview: None,
                    output_truncated: false,
                    diff: None,
                    duration_ms: None,
                    partial_effects: session::re_exports::Effects::None,
                    child_digest: None,
                    capture: None,
                    result: None,
                    store_manifest: None,
                    requested_seq: seq(),
                    started_seq: None,
                    completed_seq: None,
                });
            }
            TurnFact::ToolCallCompleted {
                tool_call,
                status,
                outcome,
                child_digest,
                ..
            } => {
                if let Some(record) = current
                    .tool_calls
                    .iter_mut()
                    .find(|c| c.tool_call_id == *tool_call)
                {
                    record.state = ToolCallState::Completed;
                    record.status = Some(*status);
                    record.summary = Some(BoundedText::truncated(outcome.summary()));
                    record.output_preview = Some(outcome.output_preview())
                        .filter(|text| !text.is_empty())
                        .map(BoundedText::truncated);
                    record.child_digest = child_digest.clone();
                }
            }
            TurnFact::RoundCompleted {
                round,
                replay,
                intent_count,
                finish_reason,
                error_class,
                usage,
                ..
            } => {
                let mut sizes = state.facts.iter().filter_map(|fact| match fact {
                    TurnFact::RoundStarted {
                        round: started,
                        context_bytes,
                        ..
                    } if started == round => Some(*context_bytes),
                    _ => None,
                });
                current.rounds.push(RoundRecord {
                    measured: RoundUsage {
                        root: state.root.as_ref().map(|root| root.id),
                        context_bytes: sizes.next_back().unwrap_or_default(),
                        usage: *usage,
                        ..measured(0, 0)
                    },
                    finish_reason: *finish_reason,
                    error_class: *error_class,
                    round: *round,
                    intent_count: *intent_count,
                    admission: None,
                    replay: replay.as_ref().map(|state| ReplayContent {
                        format: BoundedText::new(state.format().as_str()).expect("fits"),
                        body: ReplayBody::Inline(BoundedText::new(state.json()).expect("fits")),
                    }),
                });
            }
            TurnFact::RoundAdmissionClosed { round, admission } => {
                if let Some(record) = current.rounds.iter_mut().find(|row| row.round == *round) {
                    record.admission = Some(*admission);
                }
            }
            _ => {}
        }
    }
}

fn port_error() -> Error {
    Error::port("fake commit failed", std::io::Error::other("store down"))
}

impl ContextReads for FakePort {
    fn read_context(&self, thinking: ThinkingRead) -> BoxFuture<'_, Result<ContextView, Error>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("lock");
            let root = state.root.as_ref().map(|root| root.id);
            state.roots_read.push(root);
            let mut turns = state.older.clone();
            turns.extend(state.current.clone());
            Ok(ContextView {
                failed_summary: state.failed_summary.clone(),
                ..read_line(thinking, state.root.clone(), &turns)
            })
        })
    }

    fn parent_end(
        &self,
        turn: TurnId,
    ) -> BoxFuture<'_, Result<Option<hn_code_turn_engine::ParentEnd>, Error>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("lock");
            state.parents_read.push(turn);
            Ok(state.parent_ends.get(&turn).cloned())
        })
    }

    fn read_blob(
        &self,
        blob: BlobRef,
        max_bytes: usize,
    ) -> BoxFuture<'_, Result<Option<Vec<u8>>, Error>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("lock");
            state.blob_reads.push(max_bytes);
            if state.fail_blob {
                return Err(port_error());
            }
            Ok(state
                .blobs
                .iter()
                .find(|(digest, _)| *digest == blob.digest)
                .map(|(_, bytes)| bytes[..bytes.len().min(max_bytes)].to_vec()))
        })
    }
}

impl agent::Hold for FakePort {
    fn give_back(&self) {
        self.edit(|state| {
            state.slot_free = true;
            state.slot_returns += 1;
        });
    }

    fn take(&self) -> BoxFuture<'_, Result<(), agent::Error>> {
        Box::pin(async move {
            let delay = self.state.lock().expect("lock").slot_delay;
            tokio::time::sleep(delay).await;
            self.edit(|state| state.slot_free = false);
            Ok(())
        })
    }
}

impl TurnPort for FakePort {
    fn turn_slot(&self) -> &dyn agent::Hold {
        self
    }

    fn wait_for_model(&self, _round: u32) -> BoxFuture<'_, Result<(), Error>> {
        self.edit(|state| state.waits.push("model"));
        let wait = self.state.lock().expect("lock").model_wait;
        Box::pin(async move {
            tokio::time::sleep(wait).await;
            Ok(())
        })
    }

    fn wait_for_writer(&self) -> BoxFuture<'_, Result<(), Error>> {
        self.edit(|state| state.waits.push("writer"));
        Box::pin(async { Ok(()) })
    }

    fn leave_writer(&self) {
        self.edit(|state| state.waits.push("writer left"));
    }

    fn open_script(
        &self,
        _: ToolCallId,
    ) -> BoxFuture<'_, Result<Box<dyn hn_code_turn_engine::ScriptResources>, Error>> {
        Box::pin(async {
            let files = self.state.lock().expect("lock").script_files;
            let resources = FakeResources(files.then(Default::default));
            Ok(Box::new(resources) as Box<dyn hn_code_turn_engine::ScriptResources>)
        })
    }
    fn cancel_approval(
        &self,
        approval: ApprovalId,
        reason: ApprovalCancel,
    ) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move {
            self.edit(|state| {
                state.cancelled_approvals.insert(approval, reason);
            });
            Ok(())
        })
    }
    fn child_digest(
        &self,
        parent: ToolCallId,
    ) -> BoxFuture<'_, Result<event_records::ChildDigest, Error>> {
        Box::pin(async move {
            let facts = self.facts();
            let mut digest = event_records::ChildDigest::default();
            for fact in &facts {
                let TurnFact::ToolCallRequested {
                    tool_call,
                    origin: event_records::ToolOrigin::Script { parent: owner, .. },
                    tool_name,
                    effects,
                    ..
                } = fact
                else {
                    continue;
                };
                if *owner != parent {
                    continue;
                }
                digest.total += 1;
                let group = event_records::ChildGroup::from_name(tool_name.as_str());
                digest.group_mut(group).admitted += 1;
                if facts.iter().any(|fact| matches!(fact, TurnFact::ToolCallStarted { tool_call: call, .. } if call == tool_call)) {
                    digest.started += 1;
                    digest.group_mut(group).started += 1;
                    digest.world_changing_started |= effects.bits() & !1 != 0;
                }
                let result = facts
                    .iter()
                    .find_map(|fact| match fact {
                        TurnFact::ToolCallCompleted {
                            tool_call: call,
                            status,
                            partial_effects,
                            ..
                        } if call == tool_call => Some((*status, *partial_effects)),
                        _ => None,
                    })
                    .expect("all children closed before parent digest");
                let status = result.0;
                digest.group_mut(group).statuses[usize::from(status.code()) - 1] += 1;
                match status {
                    ToolStatus::Ok => digest.ok += 1,
                    ToolStatus::Error => digest.error += 1,
                    ToolStatus::TimedOut => digest.timed_out += 1,
                    ToolStatus::Cancelled => digest.cancelled += 1,
                    ToolStatus::Interrupted => digest.interrupted += 1,
                    ToolStatus::NotPermitted => digest.not_permitted += 1,
                    ToolStatus::Denied => digest.denied += 1,
                    ToolStatus::ApprovalTimedOut => digest.approval_timed_out += 1,
                    ToolStatus::WorkspaceBusy => digest.workspace_busy += 1,
                    ToolStatus::ResourceBusy => digest.resource_busy += 1,
                    ToolStatus::EnvironmentChanged => digest.environment_changed += 1,
                    ToolStatus::Unknown(_) => panic!("unknown test status"),
                }
                if result.1 == session::re_exports::Effects::Possible {
                    digest.partial_effects = event_records::Effects::Possible;
                }
            }
            digest.peak_open = digest.total;
            assert!(digest.counts_consistent(0));
            Ok(digest)
        })
    }
    fn command_environment(&self) -> BoxFuture<'_, EnvironmentAnswer> {
        Box::pin(async {
            let mut state = self.state.lock().expect("lock");
            state.environments_asked += 1;
            state
                .environment
                .clone()
                .unwrap_or_else(|| EnvironmentAnswer::Ready(CommandEnvironment::default()))
        })
    }

    fn start_child(
        &self,
        fact: TurnFact,
        environment: Option<CommandEnvironment>,
        _: CancellationToken,
    ) -> BoxFuture<'_, Result<(), Error>> {
        if environment.is_some_and(|environment| !environment.is_active()) {
            return Box::pin(async { Err(Error::environment_changed()) });
        }
        self.commit(fact)
    }

    fn commit(&self, fact: TurnFact) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move {
            if matches!(
                &fact,
                TurnFact::ToolCallRequested {
                    origin: event_records::ToolOrigin::Script { .. },
                    ..
                }
            ) {
                self.edit(|state| {
                    let (now, peak) = state.requests_in_flight;
                    state.requests_in_flight = (now + 1, peak.max(now + 1));
                });
                // Lets a second admission overlap if the engine allowed one.
                tokio::task::yield_now().await;
                self.edit(|state| state.requests_in_flight.0 -= 1);
            }
            if matches!(fact, TurnFact::ApprovalRequested { .. }) {
                let delay = self.state.lock().expect("lock").approval_commit_delay;
                tokio::time::sleep(delay).await;
            }
            let mut state = self.state.lock().expect("lock");
            if state.fail_commit.is_some_and(|fails| fails(&fact)) {
                return Err(port_error());
            }
            if let (
                TurnFact::ToolCallStarted {
                    deadline_class: event_records::ToolDeadline::Native,
                    ..
                },
                Some(kind),
            ) = (&fact, state.busy.clone())
            {
                return Err(match kind {
                    ErrorKind::WorkspaceBusy => Error::workspace_busy(),
                    _ => Error::resource_busy(),
                });
            }
            Self::apply(&mut state, &fact);
            state.facts.push(fact);
            Ok(())
        })
    }

    fn delta(&self, delta: TurnDelta) {
        self.state.lock().expect("lock").deltas.push(delta);
    }

    fn deliver_steer(&self, before_round: u32) -> BoxFuture<'_, Result<Vec<ItemId>, Error>> {
        Box::pin(async move {
            let mut guard = self.state.lock().expect("lock");
            let state = &mut *guard;
            state.boundaries.push(before_round);
            if let Some((_, root)) = state
                .root_before
                .take_if(|(round, _)| *round == before_round)
            {
                state.root = Some(root);
            }
            let (ready, later): (Vec<Steer>, Vec<Steer>) = std::mem::take(&mut state.steer)
                .into_iter()
                .partition(|s| s.from_round <= before_round);
            state.steer = later;
            let current = state.current.as_mut().expect("current turn");
            Ok(ready
                .into_iter()
                .map(|steer| {
                    current.messages.push(message(
                        TURN,
                        MessageOrigin::Steer,
                        before_round,
                        steer.text,
                    ));
                    steer.item
                })
                .collect())
        })
    }

    fn pending_steer(&self) -> BoxFuture<'_, Result<Vec<ItemId>, Error>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("lock");
            let started = |class: event_records::ToolDeadline| {
                state.facts.iter().any(|fact| {
                    matches!(fact, TurnFact::ToolCallStarted { deadline_class, .. }
                        if *deadline_class == class)
                })
            };
            let native = started(event_records::ToolDeadline::Native);
            let script = started(event_records::ToolDeadline::TurnBudget);
            let arrived = [
                state.steer_after_native_start.take_if(|_| native),
                state.steer_after_script_start.take_if(|_| script),
            ];
            state.steer.extend(arrived.into_iter().flatten());
            Ok(state.steer.iter().map(|s| s.item).collect())
        })
    }

    fn read_policy(&self) -> BoxFuture<'_, Result<Policy, Error>> {
        Box::pin(async move { Ok(self.policy.lock().expect("lock").clone()) })
    }

    fn await_approval(
        &self,
        approval: ApprovalId,
    ) -> BoxFuture<'_, Result<ApprovalVerdict, Error>> {
        Box::pin(async move {
            let configured = {
                let mut state = self.state.lock().expect("lock");
                state.approvals.push(approval);
                match state.cancelled_approvals.get(&approval) {
                    Some(ApprovalCancel::ParentAbort) => return Ok(ApprovalVerdict::Interrupted),
                    Some(ApprovalCancel::TurnHalt) => return Ok(ApprovalVerdict::CancelledByStop),
                    None => {}
                }
                let tool = state.facts.iter().find_map(|fact| match fact {
                    TurnFact::ApprovalRequested {
                        approval: id,
                        tool_name,
                        ..
                    } if *id == approval => Some(tool_name.as_str()),
                    _ => None,
                });
                tool.and_then(|tool| state.tool_approvals.get(tool))
                    .or(state.approval.as_ref())
                    .cloned()
            };
            let (delay, verdict) =
                configured.unwrap_or((Duration::ZERO, ApprovalVerdict::Denied { reason: None }));
            tokio::time::sleep(delay).await;
            if let Some(policy) = self.state.lock().expect("lock").remember.take() {
                *self.policy.lock().expect("lock") = policy;
            }
            Ok(verdict)
        })
    }

    fn open_spool(
        &self,
        tool_call: ToolCallId,
    ) -> BoxFuture<'_, Result<Box<dyn OutputSpool>, Error>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("lock");
            if state.fail_spool {
                return Err(port_error());
            }
            let spool = MemorySpool::default();
            state.spools.push((tool_call, spool.clone()));
            Ok(Box::new(spool) as Box<dyn OutputSpool>)
        })
    }
}

/// Plays the store: reads `turns`, whose last one is the leaf, down to the root's anchor.
pub fn read_line(
    thinking: ThinkingRead,
    root: Option<RootView>,
    turns: &[BranchTurn],
) -> ContextView {
    let mut reader = ContextReader::new(thinking, root);
    let leaf = turns.last().expect("a leaf").turn.turn_id;
    let mut step = reader.start(leaf);
    while let ReadStep::Turn(id) = step {
        // Some tests leave out the oldest turns.
        let Some(index) = turns.iter().position(|turn| turn.turn.turn_id == id) else {
            break;
        };
        let mut turn = turns[index].clone();
        let parent = index.checked_sub(1).map(|index| turns[index].turn.turn_id);
        turn.turn.parent_turn_id = parent.or(turn.turn.parent_turn_id);
        step = reader.push(turn).expect("the branch holds the anchor");
    }
    reader.finish(None)
}

/// A round whose request of `context_bytes` was refused for its size.
pub fn refused_round(round: u32, context_bytes: u64) -> RoundRecord {
    RoundRecord {
        round,
        finish_reason: None,
        error_class: Some(FailureClass::ContextTooLarge),
        intent_count: 0,
        admission: None,
        replay: None,
        measured: measured(context_bytes, 0),
    }
}

/// What a request of `context_bytes` with this input measured.
pub fn measured(context_bytes: u64, input: u64) -> RoundUsage {
    RoundUsage {
        root: None,
        profile_id: PROFILE,
        model: BoundedText::new("fake-model").expect("fits"),
        context_bytes,
        usage: Usage {
            input,
            ..Usage::default()
        },
    }
}

/// Everything a request is assembled from, with plain defaults.
#[derive(Clone)]
pub struct Assembly {
    pub view: ContextView,
    pub system: Option<String>,
    pub tools: Vec<ToolDescriptor>,
    pub caps: ProviderCaps,
    pub budget: ContextBudget,
    pub texts: BlobTexts,
    pub parents: BTreeMap<TurnId, ParentEnd>,
    pub hold: SummaryHold,
    pub model: RequestModel,
}

impl Assembly {
    pub fn of(turns: Vec<BranchTurn>) -> Self {
        Self {
            view: ContextView {
                root: None,
                turns,
                failed_summary: None,
            },
            system: None,
            tools: Vec::new(),
            caps: ProviderCaps {
                tool_calls: true,
                thinking: true,
                reasoning_replay: agent::ReasoningReplay::NotRequired,
                replay_format: None,
            },
            budget: ContextBudget::default(),
            texts: BlobTexts::new(),
            parents: BTreeMap::new(),
            hold: SummaryHold::None,
            model: RequestModel::from(&turn_record(TURN)),
        }
    }

    pub fn input(&self) -> ContextInput<'_> {
        ContextInput {
            view: &self.view,
            system: self.system.as_deref(),
            tools: &self.tools,
            caps: self.caps,
            budget: self.budget,
            blob_texts: &self.texts,
            parents: &self.parents,
            model: &self.model,
            hold: self.hold,
        }
    }

    /// Assembles the request of `round` in the newest turn.
    pub fn assemble(&self, round: u32) -> Result<AssembledContext, Error> {
        let turn = self.view.turns.last().expect("a turn").turn.turn_id;
        assemble(ModelCallRef::new(turn, round), &self.input())
    }

    pub fn messages(&self) -> Vec<ChatMessage> {
        let context = self.assemble(1).expect("assembles");
        context.request.messages().to_vec()
    }
}

pub fn config(change: impl FnOnce(&mut TurnConfigParts)) -> TurnConfig {
    let mut parts = TurnConfigParts::default();
    change(&mut parts);
    TurnConfig::try_new(parts).expect("valid config")
}

/// The first-event limit of [`spec`].
pub const FIRST_EVENT_MAX: Duration = Duration::from_secs(60);

pub fn spec(mode: Mode, config: TurnConfig) -> TurnSpec {
    TurnSpec {
        session_id: SESSION,
        turn_id: TURN,
        mode,
        system: Some("be brief".to_owned()),
        budget: ContextBudget::default(),
        config,
        first_event_max: FIRST_EVENT_MAX,
        model: BoundedText::new("fake-model").expect("fits"),
        switched: false,
    }
}

/// Runs one turn with the given tools.
pub async fn run(
    provider: &FakeProvider,
    tools: Vec<Arc<dyn Tool>>,
    port: &FakePort,
    spec: TurnSpec,
    cancel: CancellationToken,
) -> TurnReport {
    let registry = composition(tools);
    let tool_ports = Ports::new();
    let ports = TurnPorts {
        provider,
        tools: &registry,
        tool_ports: tool_ports.tool_ports(),
        port,
        opening: None,
    };
    run_turn(spec, ports, cancel).await
}

pub async fn run_default(
    provider: &FakeProvider,
    tools: Vec<Arc<dyn Tool>>,
    port: &FakePort,
) -> TurnReport {
    run(
        provider,
        tools,
        port,
        spec(Mode::Agent, TurnConfig::default()),
        CancellationToken::new(),
    )
    .await
}

pub fn read_effects() -> EffectSet {
    EffectSet::from(agent::Effect::ReadWorkspace)
}

pub fn write_effects() -> EffectSet {
    EffectSet::from(agent::Effect::WriteWorkspace)
}

pub fn process_effects() -> EffectSet {
    EffectSet::from(agent::Effect::RunProcess)
}

/// The statuses of every `ToolCallCompleted`, in order.
pub fn completed_statuses(port: &FakePort) -> Vec<ToolStatus> {
    port.facts()
        .iter()
        .filter_map(|fact| match fact {
            TurnFact::ToolCallCompleted {
                status,
                child_digest: None,
                ..
            } => Some(*status),
            _ => None,
        })
        .collect()
}

/// The decisions of every `ToolCallRequested`, in order.
pub fn decisions(port: &FakePort) -> Vec<session::ToolDecision> {
    port.facts()
        .iter()
        .filter_map(|fact| match fact {
            TurnFact::ToolCallRequested {
                decision,
                origin: event_records::ToolOrigin::Script { .. },
                ..
            } => Some(*decision),
            _ => None,
        })
        .collect()
}

pub fn started_deadlines(port: &FakePort) -> Vec<Duration> {
    port.facts()
        .iter()
        .filter_map(|fact| match fact {
            TurnFact::ToolCallStarted {
                deadline,
                deadline_class: event_records::ToolDeadline::Native,
                ..
            } => Some(*deadline),
            _ => None,
        })
        .collect()
}

struct FakeResources(Option<crate::script_files::FakeFiles>);
impl agent::BranchReads for FakeResources {
    fn read_range(
        &self,
        _: agent::OutputHandle,
        _: agent::ByteRange,
    ) -> BoxFuture<'_, Result<agent::RangeRead, agent::Error>> {
        Box::pin(async { Ok(agent::RangeRead::new(Vec::new(), 0)) })
    }

    fn find_calls(
        &self,
        _query: agent::CallQuery,
    ) -> BoxFuture<'_, Result<Vec<agent::CallRow>, agent::Error>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn read_result(
        &self,
        _handle: agent::OutputHandle,
    ) -> BoxFuture<'_, Result<agent::KeptResult, agent::Error>> {
        Box::pin(async {
            Err(agent::Error::new(
                agent::ErrorKind::InvalidRequest,
                "not granted",
            ))
        })
    }
}
impl agent::ScriptStore for FakeResources {
    fn load<'a>(
        &'a self,
        _: &'a agent::StoreKey,
    ) -> BoxFuture<'a, Result<Option<agent::StoreValue>, agent::Error>> {
        Box::pin(async { Ok(None) })
    }
    fn stage(&self, _: agent::StoreOp) -> Result<(), agent::Error> {
        Ok(())
    }
}
impl agent::ScriptOutput for FakeResources {
    fn print(&self, _: &str) -> agent::OutputWrite {
        agent::OutputWrite::Accepted
    }
}
impl hn_code_turn_engine::ScriptResources for FakeResources {
    fn files(&self) -> Option<&dyn agent::ScriptFiles> {
        self.0
            .as_ref()
            .map(|files| files as &dyn agent::ScriptFiles)
    }
    fn ledger(&self) -> Option<&dyn agent::ReadLedger> {
        self.0.as_ref().map(|files| files as &dyn agent::ReadLedger)
    }
    fn seal(&self, _: bool) -> BoxFuture<'_, Result<hn_code_turn_engine::ScriptSeal, Error>> {
        Box::pin(async {
            Ok(hn_code_turn_engine::ScriptSeal {
                capture: None,
                output: None,
                manifest: None,
                seen_files: session::re_exports::SeenFilesUpdate::Unchanged,
            })
        })
    }
}
/// A diff that adds one line to a new file.
pub fn new_file() -> agent::StructuredDiff {
    agent::StructuredDiff {
        files: vec![agent::FileDiff {
            path: "new.txt".to_owned(),
            old_path: None,
            change: agent::FileChange::Added,
            hunks: vec![agent::Hunk {
                old_start: 0,
                old_len: 0,
                new_start: 1,
                new_len: 1,
                lines: vec![agent::Line {
                    op: agent::LineOp::Insert,
                    text: "hello".to_owned(),
                }],
            }],
        }],
    }
}
struct FakeScript(ToolDescriptor);
impl agent::DelegatedTool for FakeScript {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.0
    }
    fn invoke<'a>(
        &'a self,
        context: agent::ScriptContext<'a>,
    ) -> BoxFuture<'a, Result<ToolOutcome, agent::Error>> {
        Box::pin(async move {
            let source = context.source().as_str();
            if source == "report" {
                let report = agent::ScriptReport::try_new(0, 0, 1, vec!["write".to_owned()])?;
                return Ok(ToolOutcome::new(AgentToolStatus::Ok, "done").with_script_report(report));
            }
            if let Some(source) = source.strip_prefix("log:") {
                let calls = serde_json::from_str(source).expect("log source");
                return log_script(&context, calls).await;
            }
            if let Some(count) = source.strip_prefix("repeat:") {
                let count = count.parse().expect("repeat count");
                let calls = vec![("read".to_owned(), "{}".to_owned()); count];
                return log_script(&context, calls).await;
            }
            if let Some(source) = source.strip_prefix("propose:") {
                let plans = serde_json::from_str(source).expect("propose source");
                return propose_script(&context, plans).await;
            }
            let (source, abandon) = source
                .strip_prefix("abandon:")
                .map_or((source, false), |body| (body, true));
            let calls: Vec<(String, String)> = serde_json::from_str(source).unwrap_or_default();
            let mut tickets = Vec::new();
            for (index, (name, args)) in calls.into_iter().enumerate() {
                let request = agent::SubCallRequest::new(
                    ToolName::try_new(name)?,
                    ToolArgs::try_new(args)?,
                    None,
                    agent::CorrelationKey::new(index as u64),
                );
                match context.sub_calls().submit(request).await {
                    Ok(ticket) => tickets.push(ticket),
                    Err(_) => break,
                }
            }
            if abandon {
                return Ok(ToolOutcome::new(AgentToolStatus::Ok, "abandoned"));
            }
            let mut output = String::new();
            context.work().rest();
            for ticket in tickets {
                let result = ticket.outcome().await;
                output.push_str(result.diagnostic());
            }
            context.work().resume().await?;
            Ok(ToolOutcome::new(AgentToolStatus::Ok, output))
        })
    }
}
/// Proposes every plan and reports the refusals. A plan named `fail` fails the script, one
/// named `wait` waits for the end of the turn.
async fn propose_script(
    context: &agent::ScriptContext<'_>,
    plans: Vec<(String, String)>,
) -> Result<ToolOutcome, agent::Error> {
    let Some(proposals) = context.proposals() else {
        return Ok(ToolOutcome::new(AgentToolStatus::Ok, "no plans here"));
    };
    let mut log = Vec::new();
    for (title, plan) in plans {
        if title == "fail" {
            let message = "it failed".to_owned();
            return Ok(ToolOutcome::new(AgentToolStatus::Error { message }, ""));
        }
        if title == "wait" {
            context.cancellation().cancelled().await;
        }
        log.push(match proposals.propose(&title, &plan) {
            Ok(()) => "proposed".to_owned(),
            Err(error) => error.message().to_owned(),
        });
    }
    Ok(ToolOutcome::new(AgentToolStatus::Ok, log.join("\n")))
}
/// Submits every call, then reports refusals and results in the order they arrive.
async fn log_script(
    context: &agent::ScriptContext<'_>,
    calls: Vec<(String, String)>,
) -> Result<ToolOutcome, agent::Error> {
    use futures_util::StreamExt;
    context.output().print("printed\n");
    let mut tickets = futures_util::stream::FuturesUnordered::new();
    let mut log = Vec::new();
    if let Some(files) = context.files() {
        log.push(format!("files in {}", files.folders().project));
    }
    for (index, (name, args)) in calls.into_iter().enumerate() {
        let request = agent::SubCallRequest::new(
            ToolName::try_new(name)?,
            ToolArgs::try_new(args)?,
            None,
            agent::CorrelationKey::new(index as u64),
        );
        match context.sub_calls().submit(request).await {
            Ok(ticket) => tickets.push(async move {
                let ordinal = ticket.ordinal();
                (ordinal, ticket.outcome().await)
            }),
            Err(error) => log.push(format!("refused {:?}: {}", error.kind(), error.message())),
        }
    }
    context.work().rest();
    while let Some((ordinal, outcome)) = tickets.next().await {
        log.push(format!("#{ordinal} {:?}", outcome.status()));
    }
    context.work().resume().await?;
    Ok(ToolOutcome::new(AgentToolStatus::Ok, log.join("\n")))
}
pub fn composition(tools: Vec<Arc<dyn Tool>>) -> agent::ToolComposition {
    let registry = StaticToolRegistry::try_new(tools).expect("distinct tools");
    let script = FakeScript(
        ToolDescriptor::try_new_delegated(
            ToolName::try_new("run_script").expect("name"),
            "fake script",
            r#"{"type":"object"}"#,
        )
        .expect("descriptor"),
    );
    agent::ToolComposition::try_new(Arc::new(registry), Arc::new(script)).expect("composition")
}
