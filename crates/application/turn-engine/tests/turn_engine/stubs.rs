//! Tool ports the fake tools never use, an in-memory spool, and policies with rules.

use std::{
    num::NonZeroUsize,
    path::Path,
    sync::{Arc, Mutex},
};

use agent::{
    BlobRef, BlobSink, ToolPorts,
    re_exports::{BlockingPool, BoxFuture, CommandExecutor, OutputSpool},
};
use exec::{BlobDigest, CommandRequest, CommandResult, ExecutionIo, SpooledOutput};
use folder::{FileLimits, LocalWorkspaceHandle};
use runtime_base::BlockingPoolLimits;
use session::{
    IdSource, Policy, Session, SessionKey, SessionSeed,
    re_exports::{
        Actor, AllowMatcher, AllowRuleSpec, AllowRuleTool, ApprovalId, ContextRootId, DeviceId,
        Effect, EventId, MasterId, MessageId, Mode, PlanId, ProjectId, QueueLimits, RuleId,
        RulePattern, SetPolicy, SummaryChoiceId, SummaryId, Timestamp, TurnId,
    },
};
use work_queue::{PolicyRuleChange, ProfileChoice, TimeoutChoice};

use crate::fixtures::SESSION;

pub struct NoExecutor;

impl CommandExecutor for NoExecutor {
    fn execute<'a>(
        &'a self,
        _root: &'a Path,
        _request: CommandRequest,
        _io: ExecutionIo<'a>,
    ) -> BoxFuture<'a, Result<CommandResult, exec::Error>> {
        Box::pin(async {
            Err(exec::Error::new(
                exec::ErrorKind::Unsupported,
                "no executor",
            ))
        })
    }
}

pub struct NoBlobs;

impl BlobSink for NoBlobs {
    fn put<'a>(
        &'a self,
        _media_type: &'a str,
        _bytes: Vec<u8>,
    ) -> BoxFuture<'a, Result<BlobRef, agent::Error>> {
        Box::pin(async { Err(agent::Error::new(agent::ErrorKind::Blobs, "no blobs")) })
    }
}

/// The session-wide tool ports; the workspace is the temp dir, never touched.
pub struct Ports {
    pool: BlockingPool,
    executor: NoExecutor,
    blobs: NoBlobs,
    operations: agent::OperationLedger,
}

impl Ports {
    pub fn new() -> Self {
        let workers = NonZeroUsize::new(1).expect("one worker");
        Self {
            pool: BlockingPool::new(BlockingPoolLimits::new(workers, 1).expect("limits")),
            executor: NoExecutor,
            blobs: NoBlobs,
            operations: agent::OperationLedger::new(),
        }
    }

    pub fn tool_ports(&self) -> ToolPorts<'_> {
        let workspace = LocalWorkspaceHandle::open(&std::env::temp_dir(), FileLimits::DEFAULT)
            .expect("temp dir is a workspace root");
        ToolPorts {
            workspace: Arc::new(workspace),
            blocking: &self.pool,
            executor: &self.executor,
            blobs: &self.blobs,
            operations: &self.operations,
            ledger: None,
            scratch: None,
        }
    }
}

/// Keeps appended bytes; shared so a test can read them after the spool is dropped.
#[derive(Clone, Default)]
pub struct MemorySpool {
    pub bytes: Arc<Mutex<Vec<u8>>>,
}

impl OutputSpool for MemorySpool {
    fn append(&self, chunk: Vec<u8>) -> BoxFuture<'_, Result<(), exec::Error>> {
        Box::pin(async move {
            self.bytes.lock().expect("spool").extend(chunk);
            Ok(())
        })
    }

    fn publish(&self) -> BoxFuture<'_, Result<SpooledOutput, exec::Error>> {
        Box::pin(async move {
            let bytes = self.bytes.lock().expect("spool");
            Ok(SpooledOutput::new(
                BlobDigest::of(&bytes),
                bytes.len() as u64,
                false,
            ))
        })
    }
}

#[derive(Default)]
struct Ids(u128);

impl Ids {
    fn next(&mut self) -> [u8; 16] {
        self.0 += 1;
        self.0.to_be_bytes()
    }
}

impl IdSource for Ids {
    fn event_id(&mut self) -> Result<EventId, session::Error> {
        Ok(EventId::from_bytes(self.next()))
    }
    fn turn_id(&mut self) -> Result<TurnId, session::Error> {
        Ok(TurnId::from_bytes(self.next()))
    }
    fn message_id(&mut self) -> Result<MessageId, session::Error> {
        Ok(MessageId::from_bytes(self.next()))
    }
    fn rule_id(&mut self) -> Result<RuleId, session::Error> {
        Ok(RuleId::from_bytes(self.next()))
    }
    fn approval_id(&mut self) -> Result<ApprovalId, session::Error> {
        Ok(ApprovalId::from_bytes(self.next()))
    }
    fn plan_id(&mut self) -> Result<PlanId, session::Error> {
        Ok(PlanId::from_bytes(self.next()))
    }
    fn summary_id(&mut self) -> Result<SummaryId, session::Error> {
        Ok(SummaryId::from_bytes(self.next()))
    }
    fn summary_choice_id(&mut self) -> Result<SummaryChoiceId, session::Error> {
        Ok(SummaryChoiceId::from_bytes(self.next()))
    }
    fn context_root_id(&mut self) -> Result<ContextRootId, session::Error> {
        Ok(ContextRootId::from_bytes(self.next()))
    }
}

/// One allow-rule: `tool` (or `*`), `effect`, and an optional argv-prefix or path-glob.
pub enum Matcher {
    Any,
    ArgvPrefix(&'static str),
    PathGlob(&'static str),
}

/// A session policy in `mode` with `rules`, built the way a session creates it.
pub fn policy_with(mode: Mode, rules: &[(&str, Effect, Matcher)]) -> Policy {
    let changes = rules
        .iter()
        .map(|(tool, effect, matcher)| {
            PolicyRuleChange::Add(AllowRuleSpec {
                tool: AllowRuleTool::new(*tool).expect("rule tool"),
                effect: *effect,
                matcher: match matcher {
                    Matcher::Any => AllowMatcher::Any,
                    Matcher::ArgvPrefix(text) => {
                        AllowMatcher::ArgvPrefix(RulePattern::new(*text).expect("pattern"))
                    }
                    Matcher::PathGlob(text) => {
                        AllowMatcher::PathGlob(RulePattern::new(*text).expect("pattern"))
                    }
                },
                environment: None,
            })
        })
        .collect();
    let change = SetPolicy::new(None, ProfileChoice::Keep, TimeoutChoice::Keep, changes)
        .expect("policy change");
    let seed = SessionSeed {
        key: SessionKey {
            session_id: SESSION,
            master_id: MasterId::from_bytes([1; 32]),
        },
        project_id: ProjectId::from_bytes([3; 16]),
        mode,
        default_profile_id: None,
        policy: Some(change),
        title: None,
        created_by: Actor::Device(DeviceId::from_bytes([7; 32])),
        created_at: Timestamp::from_unix_millis(1).expect("time"),
        limits: QueueLimits::default(),
    };
    let (_commit, session) = Session::create(&seed, &mut Ids::default())
        .expect("session")
        .into_parts();
    session.state().policy().clone()
}
