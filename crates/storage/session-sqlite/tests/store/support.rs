//! A harness that plays the actor against a real store in a temp dir.
use std::path::PathBuf;

use event_records::{
    ArgsContent, BlockKind, BoundedText, BoundedVec, Content, EffectSet, FinishReason,
    ModelCallStatus, ToolStatus, Usage,
};
use hn_code_session_sqlite::{SqliteSessionDb, SqliteSessionStore};
use session::{
    ActorInstance, ApprovalRequested, BlockStarted, Completion, CompletionPath, Error, ErrorKind,
    IdSource, Lease, ModelCallCompleted, ModelCallStarted, ModelChoice, PlannedCommit,
    ResolvedMessage, Session, SessionCommit, SessionDb, SessionKey, SessionSeed, ToolCallCompleted,
    ToolCallRequested, ToolCallStarted, ToolDecision, TurnClaim,
    re_exports::{
        Actor, ApprovalId, AttemptId, Attribution, BlockId, ContextRootId, DeviceId, EventId,
        ItemId, MasterId, MessageId, Mode, PlanId, ProfileId, ProjectId, QueueLimits, RuleId,
        SessionId, SummaryChoiceId, SummaryId, Timestamp, ToolCallId, TurnId,
    },
};
use sqlx::migrate::Migrator;
use storage_base::{OpenMode, Pragmas, SqliteDb, open_sqlite};
use tempfile::TempDir;
use work_queue::{
    Argv, Delivery, EnqueueCommand, ExecuteCommand, ExecuteTimeout, ItemPayload, Lane,
    MessageContent, TurnMessage, TurnOverrides, TurnPayload, WorkingDir,
};

pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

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

    fn summary_id(&mut self) -> Result<SummaryId, Error> {
        Ok(SummaryId::from_bytes(self.next_bytes()))
    }

    fn summary_choice_id(&mut self) -> Result<SummaryChoiceId, Error> {
        Ok(SummaryChoiceId::from_bytes(self.next_bytes()))
    }

    fn context_root_id(&mut self) -> Result<ContextRootId, Error> {
        Ok(ContextRootId::from_bytes(self.next_bytes()))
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

pub fn instance(byte: u8) -> ActorInstance {
    ActorInstance::from_bytes([byte; 16])
}

pub fn model() -> ModelChoice {
    ModelChoice {
        profile_id: profile(),
        provider_kind: BoundedText::new("openai").unwrap(),
        model: BoundedText::new("gpt").unwrap(),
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

pub fn command_payload() -> ItemPayload {
    ItemPayload::Workspace(ExecuteCommand {
        argv: Argv::new(vec!["make".to_owned()]).unwrap(),
        cwd: WorkingDir::new("").unwrap(),
        timeout: ExecuteTimeout::from_millis(1000).unwrap(),
    })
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
            ordinal: 0,
            provider_call_id: BoundedText::new("call").unwrap(),
        },
        tool_name: BoundedText::new("edit").unwrap(),
        effects,
        args: ArgsContent::Inline(BoundedText::new("{}").unwrap()),
        decision,
        subject: event_records::ToolSubject::Other(BoundedText::new("edit").unwrap()),
        args_digest: integrity_base::BlobDigest::of(b"{}"),
        args_size: 2,
        environment: None,
    }
}

pub fn tool_completed(turn: TurnId, call: ToolCallId, status: ToolStatus) -> ToolCallCompleted {
    ToolCallCompleted {
        turn_id: turn,
        tool_call_id: call,
        status,
        exit_code: Some(3),
        summary: BoundedText::new("done").unwrap(),
        output: None,
        output_preview: BoundedText::new("out").unwrap(),
        output_truncated: false,
        diff: None,
        duration_ms: Some(9),
        partial_effects: work_queue::Effects::None,
        child_digest: None,
        capture: None,
        result: None,
        store_manifest: None,
        seen_files: event_records::SeenFilesUpdate::Unchanged,
        environment: None,
    }
}

/// The error kind of a result expected to fail.
pub fn kind_of<T: std::fmt::Debug>(result: Result<T, Error>) -> ErrorKind {
    result.unwrap_err().kind().clone()
}

/// Asserts `Corrupt` on `entity`.
pub fn assert_corrupt<T: std::fmt::Debug>(
    result: Result<T, Error>,
    expected: session::SessionEntity,
) {
    match kind_of(result) {
        ErrorKind::Corrupt { entity, .. } => assert_eq!(entity, expected),
        other => panic!("expected Corrupt, got {other:?}"),
    }
}

/// A migrated database with no session, for raw constraint checks.
pub async fn empty_database() -> (SqliteDb, TempDir) {
    let dir = TempDir::new().expect("temp dir");
    let db = open_sqlite(
        &dir.path().join("session.db"),
        OpenMode::Create,
        &Pragmas::session(),
        &MIGRATOR,
    )
    .await
    .expect("open empty database");
    (db, dir)
}

/// The actor, its store and its lease.
pub struct Fixture {
    pub db: SqliteSessionDb,
    pub lease: Lease,
    pub session: Session,
    pub ids: Ids,
    pub clock: i64,
    pub path: PathBuf,
    next_item: u128,
    next_small: u8,
    _dir: TempDir,
}

impl Fixture {
    pub async fn new() -> Self {
        Self::with_seed(&seed()).await
    }

    pub async fn with_seed(seed: &SessionSeed) -> Self {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join("session.db");
        let mut ids = Ids::default();
        let (genesis, session) = Session::create(seed, &mut ids).unwrap().into_parts();
        let db = SqliteSessionStore::create(&path, seed.meta(), genesis)
            .await
            .expect("create session");
        let lease = db.acquire(instance(1), at(2)).await.expect("acquire");
        Self {
            db,
            lease,
            session,
            ids,
            clock: 10,
            path,
            next_item: 1 << 64,
            next_small: 0,
            _dir: dir,
        }
    }

    /// A second connection for tampering and for raw constraint checks.
    pub async fn raw(&self) -> SqliteDb {
        open_sqlite(
            &self.path,
            OpenMode::Existing,
            &Pragmas::session(),
            &MIGRATOR,
        )
        .await
        .expect("open raw database")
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

    /// Commits a plan and adopts the next session.
    pub async fn commit(&mut self, plan: PlannedCommit) -> SessionCommit {
        let (commit, session) = plan.into_parts();
        self.db
            .commit(&self.lease, commit.clone())
            .await
            .expect("commit");
        self.session = session;
        commit
    }

    /// Commits a plan that must fail, keeping the session.
    pub async fn commit_err(&self, plan: PlannedCommit) -> Error {
        let (commit, _) = plan.into_parts();
        self.db.commit(&self.lease, commit).await.unwrap_err()
    }

    /// Composes a commit with fresh event ids.
    pub fn build(
        &mut self,
        compose: impl FnOnce(&mut session::CommitBuilder<'_>, &mut Ids) -> Result<(), Error>,
    ) -> Result<PlannedCommit, Error> {
        let now = self.now();
        let mut builder = self.session.begin(now);
        compose(&mut builder, &mut self.ids)?;
        builder.finish()
    }

    pub fn enqueue_plan(&mut self, item: ItemId, command: &EnqueueCommand) -> PlannedCommit {
        let by = self.by();
        let mutation = self.session.queue().enqueue(item, command, by).unwrap();
        self.build(|builder, _| {
            builder.queue(mutation);
            Ok(())
        })
        .unwrap()
    }

    pub async fn enqueue(&mut self, payload: ItemPayload) -> ItemId {
        let lane = match &payload {
            ItemPayload::Turn(_) => Lane::Turn,
            ItemPayload::Workspace(_) => Lane::Workspace,
            _ => Lane::Background(work_queue::LaneKey::new("title").unwrap()),
        };
        let command =
            EnqueueCommand::new(lane, payload, TurnOverrides::default(), Delivery::NextTurn)
                .unwrap();
        let item = self.item_id();
        let plan = self.enqueue_plan(item, &command);
        self.commit(plan).await;
        item
    }

    pub async fn claim(&mut self, item: ItemId) -> TurnId {
        self.claim_with(item, message()).await
    }

    pub async fn claim_with(&mut self, item: ItemId, message: ResolvedMessage) -> TurnId {
        let claim = TurnClaim {
            item,
            model: Some(model()),
            message,
            at: self.now(),
        };
        let plan = self.session.claim_turn(claim, &mut self.ids).unwrap();
        self.commit(plan).await;
        self.session.state().running().unwrap().turn_id()
    }

    /// Enqueues and claims a plain turn.
    pub async fn start_turn(&mut self) -> (ItemId, TurnId) {
        let item = self.enqueue(turn_payload()).await;
        let turn = self.claim(item).await;
        (item, turn)
    }

    pub async fn event(&mut self, event: impl Into<session::SessionEvent>) -> SessionCommit {
        let event = event.into();
        let plan = self
            .build(|builder, ids| {
                builder.event(ids.event_id()?, Actor::Master, event)?;
                Ok(())
            })
            .unwrap();
        self.commit(plan).await
    }

    pub async fn open_round(&mut self, turn: TurnId) -> u32 {
        self.finish_parent(turn).await;
        let round = self.session.state().running().unwrap().rounds() + 1;
        self.event(ModelCallStarted {
            turn_id: turn,
            round,
            profile_id: profile(),
            model: BoundedText::new("gpt").unwrap(),
            context_root_id: self.in_effect(turn),
            context_bytes: 10,
            context_turns: 1,
        })
        .await;
        round
    }

    pub async fn close_round(&mut self, turn: TurnId, round: u32, finish: FinishReason) {
        self.event(ModelCallCompleted {
            turn_id: turn,
            round,
            status: ModelCallStatus::Ok,
            finish_reason: Some(finish),
            intent_count: u32::from(finish == FinishReason::ToolUse),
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
        })
        .await;
    }

    pub async fn open_block(&mut self, turn: TurnId, round: u32, id: u8, ordinal: u32) -> BlockId {
        let block_id = BlockId::from_bytes([id; 16]);
        self.event(BlockStarted {
            turn_id: turn,
            block_id,
            round,
            ordinal,
            kind: BlockKind::Text,
        })
        .await;
        block_id
    }

    pub async fn finish_parent(&mut self, turn: TurnId) {
        if let Some((round, end)) = self.parent_end(turn) {
            self.event(end).await;
            self.close_admission(turn, round).await;
        }
    }

    /// The end of the open script and the round it belongs to.
    pub fn parent_end(&self, turn: TurnId) -> Option<(u32, ToolCallCompleted)> {
        let running = self.session.state().running().unwrap();
        let (id, tool) = running
            .tools()
            .iter()
            .find(|(_, tool)| tool.parent.is_none())?;
        let status = if tool.aborted {
            ToolStatus::Error
        } else {
            ToolStatus::Ok
        };
        let mut end = tool_completed(turn, *id, status);
        if tool.digest.partial_effects == event_records::Effects::Possible
            || (tool.aborted && tool.digest.world_changing_started)
        {
            end.partial_effects = work_queue::Effects::Possible;
        }
        end.child_digest = Some(tool.digest.clone());
        Some((tool.round, end))
    }

    pub async fn close_admission(&mut self, turn: TurnId, round: u32) {
        let running = self.session.state().running().unwrap();
        let admitted = running.admitted_count();
        let cutoff =
            (admitted < running.intent_count()).then_some(if running.permission_cutoff() {
                event_records::RoundCutoff::PermissionDenied
            } else {
                event_records::RoundCutoff::Failure
            });
        self.event(session::RoundAdmissionClosed {
            turn_id: turn,
            round,
            admission: event_records::RoundAdmission { admitted, cutoff },
        })
        .await;
    }

    pub async fn ensure_parent(&mut self, turn: TurnId, round: u32) -> ToolCallId {
        if let Some(parent) = self
            .session
            .state()
            .running()
            .unwrap()
            .tools()
            .iter()
            .find(|(_, tool)| tool.parent.is_none())
            .map(|(id, _)| *id)
        {
            return parent;
        }
        if self
            .session
            .state()
            .running()
            .unwrap()
            .open_round()
            .is_some()
        {
            self.close_round(turn, round, FinishReason::ToolUse).await;
        }
        let mut parent_bytes = *turn.as_bytes();
        parent_bytes[..4].copy_from_slice(&round.to_be_bytes());
        parent_bytes[4] = 0xff;
        let parent = ToolCallId::from_bytes(parent_bytes);
        let mut request = tool_request(
            turn,
            round,
            0,
            EffectSet::default().with(event_records::Effect::Delegates),
            ToolDecision::Delegated,
        );
        request.tool_call_id = parent;
        request.tool_name = BoundedText::new("run_script").unwrap();
        request.subject = event_records::ToolSubject::Delegated {
            short_description: event_records::BoundedText::default(),
        };
        self.event(request).await;
        self.event(ToolCallStarted {
            turn_id: turn,
            tool_call_id: parent,
            attempt_id: AttemptId::from_bytes(parent_bytes),
            deadline_ms: 1000,
            deadline_class: event_records::ToolDeadline::TurnBudget,
            environment: None,
        })
        .await;
        parent
    }

    pub async fn request_tool(
        &mut self,
        turn: TurnId,
        round: u32,
        id: u8,
        effects: EffectSet,
        decision: ToolDecision,
    ) -> ToolCallId {
        self.request_tool_with(turn, round, id, effects, decision, |_| {})
            .await
    }

    /// Requests a child after `change` edited its request.
    pub async fn request_tool_with(
        &mut self,
        turn: TurnId,
        round: u32,
        id: u8,
        effects: EffectSet,
        decision: ToolDecision,
        change: impl FnOnce(&mut session::ToolCallRequested),
    ) -> ToolCallId {
        let tool_call_id = ToolCallId::from_bytes([id; 16]);
        let parent = self.ensure_parent(turn, round).await;
        let ordinal = self.session.state().running().unwrap().tools()[&parent]
            .digest
            .total;
        let mut request = tool_request(turn, round, id, effects, decision);
        request.origin = event_records::ToolOrigin::Script {
            parent,
            ordinal,
            line_hint: None,
        };
        change(&mut request);
        self.event(request).await;
        tool_call_id
    }

    pub async fn start_tool(&mut self, turn: TurnId, call: ToolCallId, id: u8) -> AttemptId {
        let attempt_id = AttemptId::from_bytes([id; 16]);
        self.event(ToolCallStarted {
            turn_id: turn,
            tool_call_id: call,
            attempt_id,
            deadline_ms: 1000,
            deadline_class: event_records::ToolDeadline::Native,
            environment: None,
        })
        .await;
        attempt_id
    }

    pub async fn finish_tool(&mut self, turn: TurnId, call: ToolCallId, status: ToolStatus) {
        self.event(tool_completed(turn, call, status)).await;
    }

    /// Requests a call that needs approval and opens the approval.
    pub async fn pending_approval(&mut self, turn: TurnId, round: u32, id: u8) -> ApprovalId {
        self.pending_approval_with(turn, round, id, |_| {}).await
    }

    /// Like [`Self::pending_approval`], with a change to the recorded request.
    pub async fn pending_approval_with(
        &mut self,
        turn: TurnId,
        round: u32,
        id: u8,
        change: impl FnOnce(&mut ApprovalRequested),
    ) -> ApprovalId {
        let effects = write_effects();
        let call = self
            .request_tool(turn, round, id, effects, ToolDecision::NeedsApproval)
            .await;
        let approval_id = ApprovalId::from_bytes([id; 16]);
        let mut event = ApprovalRequested {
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
                pattern: BoundedText::new("").unwrap(),
            }])
            .unwrap(),
            timeout_at: None,
            proposed_diff: None,
        };
        change(&mut event);
        self.event(event).await;
        approval_id
    }

    pub fn completion(&mut self, item: ItemId, path: CompletionPath) -> Completion {
        Completion {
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
        }
    }

    pub async fn complete(&mut self, item: ItemId, path: CompletionPath) -> SessionCommit {
        let completion = self.completion(item, path);
        let plan = self
            .session
            .complete_turn(completion, &mut self.ids)
            .unwrap();
        self.commit(plan).await
    }

    /// Asserts the store reloads to exactly what the aggregate holds in memory.
    pub async fn assert_reloads(&self) {
        let snapshot = self.db.load().await.expect("load");
        assert_eq!(Some(&snapshot.summary), self.session.summary());
        let restored = Session::restore(snapshot, QueueLimits::default()).expect("restore");
        assert_eq!(restored.state(), self.session.state());
        assert_eq!(restored.queue(), self.session.queue());
        assert_eq!(restored.head(), self.session.head());
    }
}
