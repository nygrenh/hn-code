//! The actor side of `hn_code_turn_engine::TurnPort`, run inside the turn's child task.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    fmt,
    future::{Future, poll_fn},
    pin::pin,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use agent::re_exports::{BoxFuture, OutputSpool};
use event_records::Effect;
use runtime_base::CancellationToken;
use session::{
    BranchLimits, BranchView, Policy, SessionDb,
    re_exports::{ApprovalId, BlobRef, EffectSet, ItemId, ProfileId, ToolCallId, TurnId},
};
use tokio::{sync::mpsc, sync::oneshot, time::timeout};
use turn_engine::{ApprovalVerdict, TurnDelta, TurnFact, TurnPhase, TurnPort};
use work_queue::ResourceRequest;

use crate::{
    MasterResources, ResourcePermit, SessionBlobs, SessionSpool, SessionSpools, SpoolKey,
    live::Live,
    project_folder::{ChangeRecorder, FolderGuard, FolderLock, LockMode},
};

pub(crate) use spool::SpoolHandle;

mod spool;

pub(crate) type EngineReply<T> = oneshot::Sender<Result<T, turn_engine::Error>>;

/// What the turn asks of the actor; each is answered after the actor's step.
pub(crate) enum ChildRequest {
    Commit(Box<TurnFact>, EngineReply<()>),
    DeliverSteer(u32, EngineReply<Vec<ItemId>>),
    PendingSteer(EngineReply<Vec<ItemId>>),
    ReadPolicy(EngineReply<Policy>),
    AwaitApproval(ApprovalId, EngineReply<ApprovalVerdict>),
}

impl fmt::Debug for ChildRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Commit(fact, _) => formatter.debug_tuple("Commit").field(fact).finish(),
            Self::DeliverSteer(round, _) => {
                formatter.debug_tuple("DeliverSteer").field(round).finish()
            }
            Self::PendingSteer(_) => formatter.write_str("PendingSteer"),
            Self::ReadPolicy(_) => formatter.write_str("ReadPolicy"),
            Self::AwaitApproval(approval, _) => formatter
                .debug_tuple("AwaitApproval")
                .field(approval)
                .finish(),
        }
    }
}

/// A turn request tagged with its turn, so a finished turn's leftovers are dropped.
#[derive(Debug)]
pub(crate) struct ChildMessage {
    pub(crate) turn: TurnId,
    pub(crate) request: ChildRequest,
}

/// The current tool call's folder lock, effects and spool.
#[derive(Default)]
struct ToolSlot {
    effects: Option<(ToolCallId, EffectSet)>,
    guard: Option<FolderGuard>,
    spool: Option<(ToolCallId, Arc<dyn SessionSpool>)>,
}

/// The turn's view of its actor.
pub(crate) struct ActorTurnPort {
    pub(crate) requests: mpsc::Sender<ChildMessage>,
    pub(crate) db: Arc<dyn SessionDb>,
    pub(crate) live: Arc<Live>,
    pub(crate) turn: TurnId,
    pub(crate) item: ItemId,
    pub(crate) profile: ProfileId,
    pub(crate) resources: Arc<dyn MasterResources>,
    pub(crate) folder: FolderLock,
    pub(crate) changes: Arc<ChangeRecorder>,
    pub(crate) spools: Arc<dyn SessionSpools>,
    pub(crate) blobs: Arc<dyn SessionBlobs>,
    pub(crate) cancel: CancellationToken,
    pub(crate) store_deadline: Duration,
    pub(crate) resource_wait: Duration,
    /// `model(profile)`, held from `RoundStarted` to its `RoundCompleted`.
    model_permit: Mutex<Option<ResourcePermit>>,
    /// The current round, for the wait phases this port reports.
    round: AtomicU32,
    tool: Mutex<ToolSlot>,
}

/// Builds an [`ActorTurnPort`]; the slots start empty.
pub(crate) struct TurnPortParts {
    pub(crate) requests: mpsc::Sender<ChildMessage>,
    pub(crate) db: Arc<dyn SessionDb>,
    pub(crate) live: Arc<Live>,
    pub(crate) turn: TurnId,
    pub(crate) item: ItemId,
    pub(crate) profile: ProfileId,
    pub(crate) resources: Arc<dyn MasterResources>,
    pub(crate) folder: FolderLock,
    pub(crate) changes: Arc<ChangeRecorder>,
    pub(crate) spools: Arc<dyn SessionSpools>,
    pub(crate) blobs: Arc<dyn SessionBlobs>,
    pub(crate) store_deadline: Duration,
    pub(crate) resource_wait: Duration,
}

impl ActorTurnPort {
    pub(crate) fn new(parts: TurnPortParts, cancel: CancellationToken) -> Self {
        Self {
            requests: parts.requests,
            db: parts.db,
            live: parts.live,
            turn: parts.turn,
            item: parts.item,
            profile: parts.profile,
            resources: parts.resources,
            folder: parts.folder,
            changes: parts.changes,
            spools: parts.spools,
            blobs: parts.blobs,
            cancel,
            store_deadline: parts.store_deadline,
            resource_wait: parts.resource_wait,
            model_permit: Mutex::new(None),
            round: AtomicU32::new(0),
            tool: Mutex::new(ToolSlot::default()),
        }
    }

    async fn ask<T>(
        &self,
        request: impl FnOnce(EngineReply<T>) -> ChildRequest,
    ) -> Result<T, turn_engine::Error> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(ChildMessage {
                turn: self.turn,
                request: request(reply),
            })
            .await
            .map_err(|_closed| port_error("session actor stopped"))?;
        answer
            .await
            .map_err(|_dropped| port_error("session actor stopped"))?
    }

    /// Awaits `wait`, publishing `phase` first when it does not finish at once.
    async fn report_wait<F: Future>(&self, wait: F, phase: TurnPhase) -> F::Output {
        let mut wait = pin!(wait);
        let mut reported = false;
        poll_fn(|context| {
            let polled = wait.as_mut().poll(context);
            if polled.is_pending() && !reported {
                reported = true;
                let round = self.round.load(Ordering::Relaxed);
                self.live.progress(self.turn, round, phase);
            }
            polled
        })
        .await
    }

    fn set_permit(&self, permit: Option<ResourcePermit>) {
        *self
            .model_permit
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = permit;
    }

    // A panic while holding the slot leaves a stale lock or spool that the turn's end drops.
    fn slot(&self) -> MutexGuard<'_, ToolSlot> {
        self.tool.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the folder for `tool_call` by its effects, then commits `ToolCallStarted`.
    async fn start_tool(
        &self,
        tool_call: ToolCallId,
        fact: TurnFact,
    ) -> Result<(), turn_engine::Error> {
        let effects = self
            .slot()
            .effects
            .filter(|(call, _)| *call == tool_call)
            .map(|(_, effects)| effects);
        let mode = effects.and_then(lock_mode);
        let guard = match mode {
            Some(mode) => Some(
                self.report_wait(self.folder.acquire(mode), TurnPhase::WaitingForWorkspace)
                    .await
                    .map_err(|_busy| turn_engine::Error::workspace_busy())?,
            ),
            None => None,
        };
        if mode == Some(LockMode::Exclusive) {
            self.changes.before_write(&self.cancel).await;
        }
        self.ask(|reply| ChildRequest::Commit(Box::new(fact), reply))
            .await?;
        self.slot().guard = guard;
        Ok(())
    }

    /// Commits `ToolCallCompleted`, then releases the lock and discards the spool.
    async fn complete_tool(
        &self,
        tool_call: ToolCallId,
        fact: TurnFact,
    ) -> Result<(), turn_engine::Error> {
        let committed = self
            .ask(|reply| ChildRequest::Commit(Box::new(fact), reply))
            .await;
        let spool = {
            let mut slot = self.slot();
            slot.guard = None;
            slot.effects = None;
            match slot.spool.take() {
                Some((call, spool)) if call == tool_call && committed.is_ok() => Some(spool),
                other => {
                    slot.spool = other;
                    None
                }
            }
        };
        if let Some(spool) = spool {
            // A spool left behind is removed by the next open's cleanup.
            let _discarded = timeout(self.store_deadline, spool.discard()).await;
        }
        committed
    }
}

impl fmt::Debug for ActorTurnPort {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ActorTurnPort")
            .field("turn", &self.turn)
            .field("item", &self.item)
            .finish_non_exhaustive()
    }
}

impl TurnPort for ActorTurnPort {
    fn commit(&self, fact: TurnFact) -> BoxFuture<'_, Result<(), turn_engine::Error>> {
        Box::pin(async move {
            match fact {
                TurnFact::RoundStarted { round, .. } => {
                    self.round.store(round, Ordering::Relaxed);
                    let request = ResourceRequest::model(self.profile);
                    let acquire = self.resources.acquire(request);
                    let waited = self.report_wait(acquire, TurnPhase::WaitingForResource);
                    let permit = timeout(self.resource_wait, waited)
                        .await
                        .map_err(|_elapsed| turn_engine::Error::resource_busy())?
                        .map_err(|source| {
                            turn_engine::Error::port("model slot unavailable", source)
                        })?;
                    self.set_permit(Some(permit));
                    let committed = self
                        .ask(|reply| ChildRequest::Commit(Box::new(fact), reply))
                        .await;
                    if committed.is_err() {
                        self.set_permit(None);
                    }
                    committed
                }
                TurnFact::RoundCompleted { .. } => {
                    let committed = self
                        .ask(|reply| ChildRequest::Commit(Box::new(fact), reply))
                        .await;
                    self.set_permit(None);
                    committed
                }
                TurnFact::ToolCallRequested {
                    tool_call, effects, ..
                } => {
                    self.slot().effects = Some((tool_call, effects));
                    self.ask(|reply| ChildRequest::Commit(Box::new(fact), reply))
                        .await
                }
                TurnFact::ToolCallStarted { tool_call, .. } => {
                    self.start_tool(tool_call, fact).await
                }
                TurnFact::ToolCallCompleted { tool_call, .. } => {
                    self.complete_tool(tool_call, fact).await
                }
                fact => {
                    self.ask(|reply| ChildRequest::Commit(Box::new(fact), reply))
                        .await
                }
            }
        })
    }

    fn delta(&self, delta: TurnDelta) {
        match delta {
            TurnDelta::Block { block, text } => self.live.delta(block, &text),
            TurnDelta::Phase { round, phase } => self.live.progress(self.turn, round, phase),
            TurnDelta::ToolArgs { tool_call, json } => self.live.tool_args(tool_call, json),
            TurnDelta::ToolOutput {
                tool_call,
                stream,
                offset,
                data,
            } => self
                .live
                .output_at(SpoolKey::from(tool_call), stream, offset, &data),
        }
    }

    fn deliver_steer(
        &self,
        before_round: u32,
    ) -> BoxFuture<'_, Result<Vec<ItemId>, turn_engine::Error>> {
        Box::pin(self.ask(move |reply| ChildRequest::DeliverSteer(before_round, reply)))
    }

    fn pending_steer(&self) -> BoxFuture<'_, Result<Vec<ItemId>, turn_engine::Error>> {
        Box::pin(self.ask(ChildRequest::PendingSteer))
    }

    fn read_branch(
        &self,
        limits: BranchLimits,
    ) -> BoxFuture<'_, Result<BranchView, turn_engine::Error>> {
        Box::pin(async move {
            timeout(self.store_deadline, self.db.branch_view(self.turn, limits))
                .await
                .map_err(|_elapsed| port_error("branch read timed out"))?
                .map_err(|source| turn_engine::Error::port("branch read failed", source))
        })
    }

    fn read_policy(&self) -> BoxFuture<'_, Result<Policy, turn_engine::Error>> {
        Box::pin(self.ask(ChildRequest::ReadPolicy))
    }

    fn await_approval(
        &self,
        approval: ApprovalId,
    ) -> BoxFuture<'_, Result<ApprovalVerdict, turn_engine::Error>> {
        Box::pin(self.ask(move |reply| ChildRequest::AwaitApproval(approval, reply)))
    }

    fn open_spool(
        &self,
        tool_call: ToolCallId,
    ) -> BoxFuture<'_, Result<Box<dyn OutputSpool>, turn_engine::Error>> {
        Box::pin(async move {
            let spool = timeout(self.store_deadline, self.spools.open(tool_call.into()))
                .await
                .map_err(|_elapsed| port_error("spool open timed out"))?
                .map_err(|source| turn_engine::Error::port("spool open failed", source))?;
            self.live.open_output(SpoolKey::from(tool_call));
            self.slot().spool = Some((tool_call, Arc::clone(&spool)));
            Ok(Box::new(SpoolHandle(spool)) as Box<dyn OutputSpool>)
        })
    }

    fn read_blob(
        &self,
        blob: BlobRef,
        max_bytes: usize,
    ) -> BoxFuture<'_, Result<Option<Vec<u8>>, turn_engine::Error>> {
        Box::pin(async move {
            timeout(
                self.store_deadline,
                self.blobs.read_prefix(&blob, max_bytes),
            )
            .await
            .map_err(|_elapsed| port_error("blob read timed out"))?
            .map_err(|source| turn_engine::Error::port("blob read failed", source))
        })
    }
}

/// The folder mode a tool needs by its effects; `None` when it does not touch it.
pub(crate) fn lock_mode(effects: EffectSet) -> Option<LockMode> {
    if effects.contains(Effect::WriteWorkspace) || effects.contains(Effect::RunProcess) {
        Some(LockMode::Exclusive)
    } else if effects.contains(Effect::ReadWorkspace) {
        Some(LockMode::Shared)
    } else {
        None
    }
}

fn port_error(message: &'static str) -> turn_engine::Error {
    turn_engine::Error::port(message, crate::Error::unavailable())
}
