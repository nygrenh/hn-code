//! Fake provider, tools and actor port, plus a turn runner.

use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use agent::{
    BlobRef, BlobSink, BlockIndex, BlockKind, BoundedRead, ChatRequest, EffectSet, FinishReason,
    ModelEvent, ModelProvider, OutputKind, ProviderCallId, ProviderCaps, ReasoningReplay,
    StaticToolRegistry, TokenUsage, Tool, ToolArgs, ToolContext, ToolDeadlines, ToolDescriptor,
    ToolName, ToolOutcome, ToolStatus as AgentToolStatus, WorkspaceHandle,
    re_exports::{BoxFuture, BoxStream, CancellationToken},
};
use session::{
    BlockRecord, BlockState, BranchLimits, BranchTurn, BranchView, MessageOrigin, MessageRecord,
    Policy, ToolCallRecord, ToolCallState, TurnOrigin, TurnRecord, TurnState,
    re_exports::{
        ArgsContent, BoundedText, Content, EventSeq, ItemId, MessageId, Mode, SessionId, Timestamp,
        ToolStatus, TurnId, Usage,
    },
};
use tau_turn_engine::{
    ApprovalVerdict, ApprovalWait, ContextBudget, Error, ErrorKind, TurnConfig, TurnConfigParts,
    TurnDelta, TurnFact, TurnPort, TurnPorts, TurnReport, TurnSpec, run_turn,
};

pub const TURN: TurnId = TurnId::from_bytes([7; 16]);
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
        profile_id: None,
        provider_kind: BoundedText::new("fake").expect("fits"),
        model: BoundedText::new("fake-model").expect("fits"),
        mode: Mode::Agent,
        failure_class: None,
        interrupted_effects: None,
        rounds: 0,
        usage: Usage::default(),
        active_ms: None,
        started_seq: seq(),
        finished_seq: None,
        started_at: Timestamp::from_unix_millis(0).expect("valid time"),
        finished_at: None,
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

/// A turn with only its user message.
pub fn user_turn(turn_id: TurnId, body: &str) -> BranchTurn {
    BranchTurn {
        turn: turn_record(turn_id),
        messages: vec![message(turn_id, MessageOrigin::User, 0, body)],
        blocks: Vec::new(),
        tool_calls: Vec::new(),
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
        ordinal,
        provider_call_id: BoundedText::new(call_id).expect("fits"),
        tool_name: BoundedText::new("read").expect("fits"),
        effects: event_records::EffectSet::default(),
        args: ArgsContent::Inline(BoundedText::new("{}").expect("fits")),
        decision: session::ToolDecision::AutoAllowed,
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

pub fn tool_round(id: &str, name: &str) -> Vec<Step> {
    let mut steps = tool_steps(id, name, "{}");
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
}

pub struct FakeTool {
    descriptor: ToolDescriptor,
    behavior: Behavior,
    pub invoked: Mutex<Vec<usize>>,
    port: Option<Arc<FakePort>>,
}

impl FakeTool {
    pub fn new(name: &str, effects: EffectSet, deadline: Duration, behavior: Behavior) -> Self {
        let descriptor = ToolDescriptor::try_new(
            ToolName::try_new(name).expect("valid name"),
            "a fake tool",
            "{\"type\":\"object\"}",
            effects,
            ToolDeadlines::try_new(deadline, deadline).expect("valid deadlines"),
            OutputKind::Text,
        )
        .expect("valid descriptor");
        Self {
            descriptor,
            behavior,
            invoked: Mutex::new(Vec::new()),
            port: None,
        }
    }

    /// Records how many facts were committed when each invocation began.
    pub fn watching(mut self, port: Arc<FakePort>) -> Self {
        self.port = Some(port);
        self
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
        let behavior = self.behavior.clone();
        Box::pin(async move {
            context.progress().output("working");
            match behavior {
                Behavior::Reply(text) => Ok(ToolOutcome::new(AgentToolStatus::Ok, text)),
                Behavior::Hang => std::future::pending().await,
                Behavior::HonourCancel => {
                    context.cancellation().cancelled().await;
                    Ok(ToolOutcome::new(AgentToolStatus::Cancelled, "cancelled"))
                }
                Behavior::Fail(kind) => Err(agent::Error::new(kind, "tool port failed")),
            }
        })
    }
}

pub struct NoWorkspace;

impl WorkspaceHandle for NoWorkspace {
    fn root(&self) -> &Path {
        Path::new("/nonexistent")
    }

    fn read_file<'a>(
        &'a self,
        _path: &'a Path,
        _limit: u64,
    ) -> BoxFuture<'a, Result<BoundedRead, agent::Error>> {
        Box::pin(async {
            Err(agent::Error::new(
                agent::ErrorKind::Workspace,
                "no workspace",
            ))
        })
    }

    fn write_file<'a>(
        &'a self,
        _path: &'a Path,
        _contents: &'a [u8],
    ) -> BoxFuture<'a, Result<(), agent::Error>> {
        Box::pin(async {
            Err(agent::Error::new(
                agent::ErrorKind::Workspace,
                "no workspace",
            ))
        })
    }
}

impl BlobSink for NoWorkspace {
    fn put<'a>(
        &'a self,
        _media_type: &'a str,
        _bytes: Vec<u8>,
    ) -> BoxFuture<'a, Result<BlobRef, agent::Error>> {
        Box::pin(async { Err(agent::Error::new(agent::ErrorKind::Blobs, "no blobs")) })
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
    pub facts: Vec<TurnFact>,
    pub deltas: Vec<TurnDelta>,
    pub older: Vec<BranchTurn>,
    pub current: Option<BranchTurn>,
    pub steer: Vec<Steer>,
    pub boundaries: Vec<u32>,
    pub approval: Option<(Duration, ApprovalVerdict)>,
    pub approvals: Vec<ApprovalWait>,
    pub fail_commit: Option<fn(&TurnFact) -> bool>,
    pub busy: Option<ErrorKind>,
}

/// Plays the actor: commits facts into an in-memory current turn.
pub struct FakePort {
    pub state: Mutex<PortState>,
    pub policy: Policy,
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
            policy: Policy::new(mode, None),
        }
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

    fn apply(state: &mut PortState, fact: &TurnFact) {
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
                ordinal,
                provider_call_id,
                tool_name,
                effects,
                args,
                decision,
            } => {
                current.tool_calls.push(ToolCallRecord {
                    tool_call_id: *tool_call,
                    turn_id: TURN,
                    round: *round,
                    ordinal: *ordinal,
                    provider_call_id: BoundedText::new(provider_call_id.as_str()).expect("fits"),
                    tool_name: BoundedText::new(tool_name.as_str()).expect("fits"),
                    effects: *effects,
                    args: ArgsContent::Inline(BoundedText::truncated(args.as_str())),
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
                    requested_seq: seq(),
                    started_seq: None,
                    completed_seq: None,
                });
            }
            TurnFact::ToolCallCompleted {
                tool_call,
                status,
                outcome,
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
                }
            }
            _ => {}
        }
    }
}

fn port_error() -> Error {
    Error::port("fake commit failed", std::io::Error::other("store down"))
}

impl TurnPort for FakePort {
    fn commit(&self, fact: TurnFact) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("lock");
            if state.fail_commit.is_some_and(|fails| fails(&fact)) {
                return Err(port_error());
            }
            if let (TurnFact::ToolCallStarted { .. }, Some(kind)) = (&fact, state.busy.clone()) {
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
            Ok(self
                .state
                .lock()
                .expect("lock")
                .steer
                .iter()
                .map(|s| s.item)
                .collect())
        })
    }

    fn read_branch(&self, _limits: BranchLimits) -> BoxFuture<'_, Result<BranchView, Error>> {
        Box::pin(async move {
            let state = self.state.lock().expect("lock");
            let mut turns = state.older.clone();
            turns.extend(state.current.clone());
            Ok(BranchView {
                turns,
                truncated: false,
            })
        })
    }

    fn read_policy(&self) -> BoxFuture<'_, Result<Policy, Error>> {
        Box::pin(async move { Ok(self.policy.clone()) })
    }

    fn await_approval(&self, wait: ApprovalWait) -> BoxFuture<'_, Result<ApprovalVerdict, Error>> {
        Box::pin(async move {
            let configured = {
                let mut state = self.state.lock().expect("lock");
                state.approvals.push(wait);
                state.approval.clone()
            };
            let (delay, verdict) =
                configured.unwrap_or((Duration::ZERO, ApprovalVerdict::Denied { reason: None }));
            tokio::time::sleep(delay).await;
            Ok(verdict)
        })
    }
}

pub fn config(change: impl FnOnce(&mut TurnConfigParts)) -> TurnConfig {
    let mut parts = TurnConfigParts::default();
    change(&mut parts);
    TurnConfig::try_new(parts).expect("valid config")
}

pub fn spec(mode: Mode, config: TurnConfig) -> TurnSpec {
    TurnSpec {
        session_id: SESSION,
        turn_id: TURN,
        mode,
        system: Some("be brief".to_owned()),
        budget: ContextBudget::default(),
        config,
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
    let registry = StaticToolRegistry::try_new(tools).expect("distinct tools");
    let ports = TurnPorts {
        provider,
        tools: &registry,
        workspace: &NoWorkspace,
        blobs: &NoWorkspace,
        port,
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
