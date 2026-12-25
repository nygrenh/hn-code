//! A harness that plays the actor and the store.

use event_records::{
    ArgsContent, BlockKind, BoundedText, BoundedVec, Content, EffectSet, EncodedRecord,
    FinishReason, ModelCallStatus, ToolStatus, Usage,
};
use hn_code_session::{
    ApprovalRequested, BlockStarted, Completion, CompletionPath, Error, ErrorKind, IdSource,
    MessageSource, ModelCallCompleted, ModelCallStarted, ModelChoice, PlannedCommit,
    ResolvedMessage, Session, SessionCommit, SessionKey, SessionSeed, ToolCallCompleted,
    ToolCallRequested, ToolCallStarted, ToolDecision, TurnClaim, ValidationRule,
    re_exports::{
        Actor, ApprovalId, AttemptId, Attribution, BlockId, ContextRootId, DeviceId, EventId,
        ItemId, MasterId, MessageId, Mode, PlanId, ProfileId, ProjectId, QueueLimits, RuleId,
        SessionId, SummaryChoiceId, SummaryId, Timestamp, ToolCallId, TurnId,
    },
};
use work_queue::{
    Delivery, EnqueueCommand, ItemPayload, Lane, MessageContent, RetryCommand, TurnMessage,
    TurnOverrides, TurnPayload, WorkItem, WorkItemParts,
};

use crate::rows::Rows;

/// Mints sequential ids.
#[derive(Default)]
pub struct Ids(u128);

impl Ids {
    fn next_bytes(&mut self) -> [u8; 16] {
        self.0 += 1;
        self.0.to_be_bytes()
    }
}

impl IdSource for Ids {
    fn event_id(&mut self) -> Result<EventId, Error> {
        Ok(EventId::from_bytes(self.next_bytes()))
    }

    fn turn_id(&mut self) -> Result<TurnId, Error> {
        Ok(TurnId::from_bytes(self.next_bytes()))
    }

    fn message_id(&mut self) -> Result<MessageId, Error> {
        Ok(MessageId::from_bytes(self.next_bytes()))
    }

    fn rule_id(&mut self) -> Result<RuleId, Error> {
        Ok(RuleId::from_bytes(self.next_bytes()))
    }

    fn approval_id(&mut self) -> Result<ApprovalId, Error> {
        Ok(ApprovalId::from_bytes(self.next_bytes()))
    }

    fn plan_id(&mut self) -> Result<PlanId, Error> {
        Ok(PlanId::from_bytes(self.next_bytes()))
    }

    fn context_root_id(&mut self) -> Result<ContextRootId, Error> {
        Ok(ContextRootId::from_bytes(self.next_bytes()))
    }

    fn summary_id(&mut self) -> Result<SummaryId, Error> {
        Ok(SummaryId::from_bytes(self.next_bytes()))
    }

    fn summary_choice_id(&mut self) -> Result<SummaryChoiceId, Error> {
        Ok(SummaryChoiceId::from_bytes(self.next_bytes()))
    }
}

pub fn at(millis: i64) -> Timestamp {
    Timestamp::from_unix_millis(millis).unwrap()
}

pub fn device() -> Actor {
    Actor::Device(DeviceId::from_bytes([7; 32]))
}

pub fn master_id() -> MasterId {
    MasterId::from_bytes([1; 32])
}

pub fn key() -> SessionKey {
    SessionKey {
        session_id: SessionId::from_bytes([2; 16]),
        master_id: master_id(),
    }
}

pub fn project_id() -> ProjectId {
    ProjectId::from_bytes([3; 16])
}

pub fn profile() -> ProfileId {
    ProfileId::from_bytes([4; 16])
}

pub fn seed() -> SessionSeed {
    SessionSeed {
        key: key(),
        project_id: project_id(),
        mode: Mode::Agent,
        default_profile_id: Some(profile()),
        policy: None,
        title: None,
        created_by: device(),
        created_at: at(1),
        limits: QueueLimits::default(),
    }
}

pub fn model() -> ModelChoice {
    ModelChoice {
        profile_id: profile(),
        provider_kind: BoundedText::new("openai").unwrap(),
        model: BoundedText::new("gpt").unwrap(),
    }
}

/// A model of another profile, with a smaller window.
pub fn small_model() -> ModelChoice {
    ModelChoice {
        profile_id: ProfileId::from_bytes([5; 16]),
        provider_kind: BoundedText::new("local").unwrap(),
        model: BoundedText::new("qwen").unwrap(),
    }
}

pub fn message() -> ResolvedMessage {
    ResolvedMessage::new(
        Content::Inline(BoundedText::new("hello").unwrap()),
        BoundedVec::empty(),
    )
}

pub fn turn_payload() -> ItemPayload {
    let content = MessageContent::inline("hello").unwrap();
    ItemPayload::Turn(TurnPayload::Turn(
        TurnMessage::new(content, Vec::new()).unwrap(),
    ))
}

pub fn rule_of<T: std::fmt::Debug>(result: Result<T, Error>) -> ValidationRule {
    match result.unwrap_err().kind() {
        ErrorKind::Validation { rule } => rule,
        other => panic!("expected a validation error, got {other:?}"),
    }
}

/// The actor plus an in-memory store: log, projection rows and attempts.
pub struct Harness {
    pub session: Session,
    pub log: Vec<EncodedRecord>,
    pub rows: Rows,
    pub ids: Ids,
    pub clock: i64,
    next_item: u128,
    next_small: u8,
}

impl Harness {
    pub fn new() -> Self {
        Self::with_seed(&seed())
    }

    pub fn with_seed(seed: &SessionSeed) -> Self {
        let mut ids = Ids::default();
        let plan = Session::create(seed, &mut ids).unwrap();
        let (commit, session) = plan.into_parts();
        let mut harness = Self {
            session,
            log: Vec::new(),
            rows: Rows::new(seed.meta()),
            ids,
            clock: 10,
            next_item: 1 << 64,
            next_small: 0,
        };
        harness.store(&commit);
        harness
    }

    /// Returns a small id unique within a test, for tool, block and approval ids.
    pub fn fresh(&mut self) -> u8 {
        self.next_small += 1;
        self.next_small
    }

    pub fn now(&mut self) -> Timestamp {
        self.clock += 1;
        at(self.clock)
    }

    pub fn by(&mut self) -> Attribution {
        Attribution {
            by: device(),
            at: self.now(),
        }
    }

    pub fn item_id(&mut self) -> ItemId {
        self.next_item += 1;
        ItemId::from_bytes(self.next_item.to_be_bytes())
    }

    fn store(&mut self, commit: &SessionCommit) {
        self.log
            .extend(commit.events().iter().map(|event| event.record.clone()));
        self.rows.apply_commit(commit);
    }

    /// Commits a plan and adopts the next session.
    pub fn commit(&mut self, plan: PlannedCommit) -> SessionCommit {
        let (commit, session) = plan.into_parts();
        self.store(&commit);
        self.session = session;
        commit
    }

    /// Runs a closure that composes a commit with fresh event ids.
    pub fn build(
        &mut self,
        compose: impl FnOnce(&mut hn_code_session::CommitBuilder<'_>, &mut Ids) -> Result<(), Error>,
    ) -> Result<PlannedCommit, Error> {
        let now = self.now();
        let mut builder = self.session.begin(now);
        compose(&mut builder, &mut self.ids)?;
        builder.finish()
    }

    pub fn enqueue(&mut self, payload: ItemPayload) -> ItemId {
        self.enqueue_with(payload, TurnOverrides::default())
    }

    pub fn enqueue_with(&mut self, payload: ItemPayload, overrides: TurnOverrides) -> ItemId {
        let item = self.item_id();
        let by = self.by();
        let command =
            EnqueueCommand::new(Lane::Turn, payload, overrides, Delivery::NextTurn).unwrap();
        let mutation = self.session.queue().enqueue(item, &command, by).unwrap();
        let plan = self
            .build(|builder, _| {
                builder.queue(mutation);
                Ok(())
            })
            .unwrap();
        self.commit(plan);
        item
    }

    pub fn claim(&mut self, item: ItemId) -> TurnId {
        let claim = self.turn_claim(item);
        let plan = self.session.claim_turn(claim, &mut self.ids).unwrap();
        self.commit(plan);
        self.session.state().running().unwrap().turn_id()
    }

    pub fn turn_claim(&mut self, item: ItemId) -> TurnClaim {
        let row = self.session.queue().item(item).unwrap();
        let message = match self.session.message_source(row) {
            Some(MessageSource::PlanNote(note)) => ResolvedMessage::from_note(note).unwrap(),
            _ => message(),
        };
        TurnClaim {
            item,
            model: Some(model()),
            message,
            at: self.now(),
        }
    }

    /// Enqueues and claims a plain turn.
    pub fn start_turn(&mut self) -> (ItemId, TurnId) {
        let item = self.enqueue(turn_payload());
        let turn = self.claim(item);
        (item, turn)
    }

    /// Queues the retry of a finished item whose row held `payload`.
    pub fn retry_failed(&mut self, item: ItemId, payload: ItemPayload) -> ItemId {
        let by = self.by();
        // The terminal row comes from the store in production.
        let row = WorkItem::try_from(WorkItemParts {
            id: item,
            lane: Lane::Turn,
            resources: work_queue::admission_resources(&payload),
            payload,
            state: work_queue::ItemState::Failed {
                class: work_queue::FailureClass::Internal,
                message: None,
            },
            position: work_queue::LanePosition::new(1),
            delivery: Delivery::NextTurn,
            overrides: TurnOverrides::default(),
            retry_of: None,
            revision: work_queue::ItemRevision::INITIAL,
            submitted: by,
            edited: None,
            claimed_at: Some(by.at),
            cancel_requested_at: None,
            finished_at: Some(by.at),
        })
        .unwrap();
        let command = RetryCommand {
            item,
            overrides: None,
        };
        let retry = self.item_id();
        let queue = self.session.queue();
        let mutation = queue.retry(retry, &command, &row, by).unwrap();
        let plan = self.build(|builder, _| {
            builder.queue(mutation);
            Ok(())
        });
        self.commit(plan.unwrap());
        retry
    }

    pub fn event(&mut self, event: impl Into<hn_code_session::SessionEvent>) {
        let event = event.into();
        let plan = self
            .build(|builder, ids| {
                builder.event(ids.event_id()?, Actor::Master, event)?;
                Ok(())
            })
            .unwrap();
        self.commit(plan);
    }

    pub fn open_round(&mut self, turn: TurnId) -> u32 {
        self.finish_parent(turn);
        let round = self.session.state().running().unwrap().rounds() + 1;
        self.event(ModelCallStarted {
            turn_id: turn,
            round,
            profile_id: profile(),
            model: BoundedText::new("gpt").unwrap(),
            context_root_id: self.in_effect(turn),
            context_bytes: 10,
            context_turns: 1,
        });
        round
    }

    /// A round whose request failed.
    pub fn fail_round(&mut self, turn: TurnId, class: work_queue::FailureClass) {
        let round = self.open_round(turn);
        self.event(ModelCallCompleted {
            turn_id: turn,
            round,
            status: ModelCallStatus::Error,
            finish_reason: None,
            intent_count: 0,
            error_class: Some(class),
            usage: Usage::default(),
            latency_ms: 5,
            first_event_ms: None,
            served_model: None,
            served_provider: None,
            replay: None,
        });
    }

    pub fn close_round(&mut self, turn: TurnId, round: u32, finish: FinishReason) {
        self.close_round_with_intents(
            turn,
            round,
            finish,
            u32::from(finish == FinishReason::ToolUse),
        );
    }

    pub fn close_round_with_intents(
        &mut self,
        turn: TurnId,
        round: u32,
        finish: FinishReason,
        intent_count: u32,
    ) {
        self.event(ModelCallCompleted {
            turn_id: turn,
            round,
            status: ModelCallStatus::Ok,
            finish_reason: Some(finish),
            intent_count,
            error_class: None,
            usage: Usage {
                input: 3,
                output: 4,
                ..Usage::default()
            },
            latency_ms: 5,
            first_event_ms: Some(1),
            served_model: None,
            served_provider: None,
            replay: None,
        });
    }

    pub fn open_block(&mut self, turn: TurnId, round: u32, id: u8) -> BlockId {
        let block_id = BlockId::from_bytes([id; 16]);
        let ordinal = self
            .rows
            .blocks
            .values()
            .filter(|block| block.turn_id == turn)
            .count();
        self.event(BlockStarted {
            turn_id: turn,
            block_id,
            round,
            ordinal: u32::try_from(ordinal).unwrap(),
            kind: BlockKind::Text,
        });
        block_id
    }

    pub fn finish_parent(&mut self, turn: TurnId) {
        let parent = self.session.state().running().and_then(|run| {
            run.tools()
                .iter()
                .find(|(_, tool)| tool.decision == ToolDecision::Delegated)
                .map(|(id, tool)| (*id, tool.clone()))
        });
        if let Some((id, tool)) = parent {
            let mut end = tool_completed(
                turn,
                id,
                if tool.aborted {
                    ToolStatus::Error
                } else {
                    ToolStatus::Ok
                },
            );
            if tool.digest.partial_effects == event_records::Effects::Possible
                || (tool.aborted && tool.digest.world_changing_started)
            {
                end.partial_effects = work_queue::Effects::Possible;
            }
            end.child_digest = Some(tool.digest);
            self.event(end);
            let run = self.session.state().running().unwrap();
            let round = run.rounds();
            let admitted = run.admitted_count();
            let cutoff = (admitted < run.intent_count()).then_some(if run.permission_cutoff() {
                event_records::RoundCutoff::PermissionDenied
            } else {
                event_records::RoundCutoff::Failure
            });
            self.event(hn_code_session::RoundAdmissionClosed {
                turn_id: turn,
                round,
                admission: event_records::RoundAdmission { admitted, cutoff },
            });
        }
    }

    pub fn ensure_parent(&mut self, turn: TurnId, round: u32) -> ToolCallId {
        if let Some(id) = self
            .session
            .state()
            .running()
            .unwrap()
            .tools()
            .iter()
            .find(|(_, tool)| tool.decision == ToolDecision::Delegated)
            .map(|(id, _)| *id)
        {
            return id;
        }
        if self
            .session
            .state()
            .running()
            .unwrap()
            .open_round()
            .is_some()
        {
            self.close_round(turn, round, FinishReason::ToolUse);
        }
        let mut bytes = [255; 16];
        bytes[..4].copy_from_slice(&round.to_be_bytes());
        bytes[4..12].copy_from_slice(&turn.as_bytes()[8..]);
        let id = ToolCallId::from_bytes(bytes);
        let mut request = tool_request(
            turn,
            round,
            0,
            EffectSet::default().with(event_records::Effect::Delegates),
            ToolDecision::Delegated,
        );
        request.tool_call_id = id;
        request.tool_name = BoundedText::new("run_script").unwrap();
        request.origin = event_records::ToolOrigin::Model {
            provider_call_id: BoundedText::new("script").unwrap(),
            ordinal: 0,
        };
        self.event(request);
        self.event(ToolCallStarted {
            turn_id: turn,
            tool_call_id: id,
            attempt_id: AttemptId::from_bytes(bytes),
            deadline_ms: 1000,
            deadline_class: event_records::ToolDeadline::TurnBudget,
            environment: None,
        });
        id
    }

    pub fn child_request(
        &self,
        turn: TurnId,
        round: u32,
        id: u8,
        effects: EffectSet,
        decision: ToolDecision,
    ) -> ToolCallRequested {
        let run = self.session.state().running().unwrap();
        let (parent, tool) = run
            .tools()
            .iter()
            .find(|(_, tool)| tool.decision == ToolDecision::Delegated)
            .unwrap();
        let mut request = tool_request(turn, round, id, effects, decision);
        request.origin = event_records::ToolOrigin::Script {
            parent: *parent,
            ordinal: tool.digest.total,
            line_hint: None,
        };
        request
    }

    pub fn request_tool(
        &mut self,
        turn: TurnId,
        round: u32,
        id: u8,
        effects: EffectSet,
        decision: ToolDecision,
    ) -> ToolCallId {
        let tool_call_id = ToolCallId::from_bytes([id; 16]);
        self.ensure_parent(turn, round);
        self.event(self.child_request(turn, round, id, effects, decision));
        tool_call_id
    }

    pub fn start_tool(&mut self, turn: TurnId, call: ToolCallId, id: u8) -> AttemptId {
        let attempt_id = AttemptId::from_bytes([id; 16]);
        self.event(ToolCallStarted {
            turn_id: turn,
            tool_call_id: call,
            attempt_id,
            deadline_ms: 1000,
            deadline_class: event_records::ToolDeadline::Native,
            environment: None,
        });
        attempt_id
    }

    pub fn finish_tool(&mut self, turn: TurnId, call: ToolCallId, status: ToolStatus) {
        self.event(tool_completed(turn, call, status));
    }

    /// Requests a call that needs approval and opens the approval.
    pub fn pending_approval(&mut self, turn: TurnId, round: u32, id: u8) -> ApprovalId {
        let effects = write_effects();
        let call = self.request_tool(turn, round, id, effects, ToolDecision::NeedsApproval);
        let approval_id = ApprovalId::from_bytes([id; 16]);
        self.event(ApprovalRequested {
            approval_id,
            turn_id: turn,
            tool_call_id: call,
            tool_name: BoundedText::new("edit").unwrap(),
            effects,
            args_preview: BoundedText::new("{}").unwrap(),
            args: None,
            args_digest: integrity_base::BlobDigest::of(b"{}"),
            args_size: 2,
            environment: None,
            remember_scopes: event_records::BoundedVec::new(vec![event_records::ApprovalScope {
                effect: event_records::Effect::WriteWorkspace,
                matcher: event_records::Matcher::Any,
                pattern: BoundedText::default(),
            }])
            .unwrap(),
            timeout_at: None,
            proposed_diff: None,
        });
        approval_id
    }

    pub fn complete(&mut self, item: ItemId, path: CompletionPath) -> SessionCommit {
        let completion = Completion {
            item,
            path,
            stop: None,
            open_blocks: Vec::new(),
            spools: Vec::new(),
            active_ms: 1,
            wall_ms: 2,
            changes: None,
            cleanup_incomplete: false,
            at: self.now(),
        };
        let plan = self
            .session
            .complete_turn(completion, &mut self.ids)
            .unwrap();
        self.commit(plan)
    }

    /// Runs a plain turn to completion.
    pub fn finished_turn(&mut self) -> (ItemId, TurnId) {
        let (item, turn) = self.start_turn();
        self.complete(item, CompletionPath::Completed);
        (item, turn)
    }
}

pub fn write_effects() -> EffectSet {
    EffectSet::default().with(event_records::Effect::WriteWorkspace)
}

pub fn read_effects() -> EffectSet {
    EffectSet::default().with(event_records::Effect::ReadWorkspace)
}

pub fn tool_request(
    turn: TurnId,
    round: u32,
    id: u8,
    effects: EffectSet,
    decision: ToolDecision,
) -> ToolCallRequested {
    ToolCallRequested {
        turn_id: turn,
        tool_call_id: ToolCallId::from_bytes([id; 16]),
        round,
        origin: event_records::ToolOrigin::Model {
            ordinal: u32::from(id),
            provider_call_id: BoundedText::new("call").unwrap(),
        },
        tool_name: BoundedText::new("edit").unwrap(),
        effects,
        args: ArgsContent::Inline(BoundedText::new("{}").unwrap()),
        args_digest: integrity_base::BlobDigest::of(b"{}"),
        args_size: 2,
        environment: None,
        subject: if decision == ToolDecision::Delegated {
            event_records::ToolSubject::Delegated {
                short_description: event_records::BoundedText::default(),
            }
        } else if decision == ToolDecision::NotPermitted && effects.bits() == 0 {
            event_records::ToolSubject::Refusal
        } else {
            event_records::ToolSubject::Other(BoundedText::default())
        },
        decision,
    }
}

pub fn tool_completed(turn: TurnId, call: ToolCallId, status: ToolStatus) -> ToolCallCompleted {
    ToolCallCompleted {
        turn_id: turn,
        tool_call_id: call,
        status,
        exit_code: None,
        summary: BoundedText::default(),
        output: None,
        output_preview: BoundedText::default(),
        output_truncated: false,
        diff: None,
        duration_ms: None,
        partial_effects: work_queue::Effects::None,
        child_digest: None,
        capture: None,
        result: None,
        store_manifest: None,
        seen_files: event_records::SeenFilesUpdate::Unchanged,
        environment: None,
    }
}
