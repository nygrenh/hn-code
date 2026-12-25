//! The actor side of `hn_code_turn_engine::TurnPort`, run inside the turn's child task.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    collections::BTreeMap,
    fmt,
    future::Future,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use agent::re_exports::{BoxFuture, CommandEnvironment, OutputSpool};
use event_records::Effect;
use runtime_base::CancellationToken;
use session::{
    ContextView, Policy, SessionDb, ThinkingRead,
    re_exports::{ApprovalId, BlobRef, EffectSet, ItemId, SummaryId, ToolCallId, TurnId},
};
use tokio::{sync::mpsc, sync::oneshot, time::timeout};
use turn_engine::{
    ApprovalCancel, ApprovalVerdict, ContextReads, EnvironmentAnswer, ParentEnd, TurnDelta,
    TurnFact, TurnPhase, TurnPort,
};

use crate::{
    SessionBlobs, SessionSpool, SessionSpools, SpoolKey,
    context_usage::{Branch, BranchReader},
    live::{Live, ProgressOf},
    project_folder::{ChangeRecorder, FolderGuard, FolderLock, LockMode},
    script_files::ScriptFileAccess,
    work_slots::{WorkSlots, when_pending},
};

pub(crate) use spool::SpoolHandle;
use tool::ToolSlot;
#[cfg(test)]
pub(crate) use tool::lock_mode;

mod operation;
mod script;
mod spool;
mod tool;

pub(crate) type EngineReply<T> = oneshot::Sender<Result<T, turn_engine::Error>>;

/// What the turn asks of the actor; each is answered after the actor's step.
pub(crate) enum ChildRequest {
    Commit(Box<TurnFact>, EngineReply<()>),
    DeliverSteer(u32, EngineReply<Vec<ItemId>>),
    PendingSteer(EngineReply<Vec<ItemId>>),
    ReadPolicy(EngineReply<Policy>),
    AwaitApproval(ApprovalId, EngineReply<ApprovalVerdict>),
    CancelApproval(ApprovalId, ApprovalCancel, EngineReply<()>),
    ChildDigest(ToolCallId, EngineReply<session::re_exports::ChildDigest>),
    OnAncestry(TurnId, EngineReply<bool>),
}

impl fmt::Debug for ChildRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Commit(fact, _) => formatter.debug_tuple("Commit").field(fact).finish(),
            Self::DeliverSteer(round, _) => {
                formatter.debug_tuple("DeliverSteer").field(round).finish()
            }
            Self::CancelApproval(id, reason, _) => formatter
                .debug_tuple("CancelApproval")
                .field(id)
                .field(reason)
                .finish(),
            Self::ChildDigest(id, _) => formatter.debug_tuple("ChildDigest").field(id).finish(),
            Self::OnAncestry(turn, _) => formatter.debug_tuple("OnAncestry").field(turn).finish(),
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

/// The turn's view of its actor.
pub(crate) struct ActorTurnPort {
    pub(crate) requests: mpsc::Sender<ChildMessage>,
    pub(crate) db: Arc<dyn SessionDb>,
    pub(crate) live: Arc<Live>,
    pub(crate) turn: TurnId,
    pub(crate) item: ItemId,
    pub(crate) operations: crate::PhysicalOperations,
    pub(crate) folder: FolderLock,
    pub(crate) changes: Arc<ChangeRecorder>,
    pub(crate) environment: Arc<dyn crate::CommandEnvironments>,
    pub(crate) spools: Arc<dyn SessionSpools>,
    pub(crate) blobs: Arc<dyn SessionBlobs>,
    pub(crate) files: ScriptFileAccess,
    pub(crate) cancel: CancellationToken,
    pub(crate) store_deadline: Duration,
    /// Reads the turn's own branch.
    branch: BranchReader,
    /// The current round, for the wait phases this port reports.
    round: AtomicU32,
    tool: Mutex<BTreeMap<ToolCallId, ToolSlot>>,
    /// The model slot, held to the round's `RoundCompleted`, and `session-active`.
    slots: Arc<WorkSlots>,
    /// The same at the server of another model that writes a summary first.
    writer: Option<WorkSlots>,
    /// The summary the turn runs now, whose waits are not the round's.
    summary: Mutex<Option<SummaryId>>,
}

/// Builds an [`ActorTurnPort`]; the slots start empty.
pub(crate) struct TurnPortParts {
    pub(crate) requests: mpsc::Sender<ChildMessage>,
    pub(crate) db: Arc<dyn SessionDb>,
    pub(crate) live: Arc<Live>,
    pub(crate) turn: TurnId,
    pub(crate) item: ItemId,
    pub(crate) operations: crate::PhysicalOperations,
    pub(crate) folder: FolderLock,
    pub(crate) changes: Arc<ChangeRecorder>,
    pub(crate) environment: Arc<dyn crate::CommandEnvironments>,
    pub(crate) spools: Arc<dyn SessionSpools>,
    pub(crate) blobs: Arc<dyn SessionBlobs>,
    pub(crate) files: ScriptFileAccess,
    pub(crate) store_deadline: Duration,
    pub(crate) slots: Arc<WorkSlots>,
    pub(crate) writer: Option<WorkSlots>,
}

impl ActorTurnPort {
    pub(crate) fn new(parts: TurnPortParts, cancel: CancellationToken) -> Self {
        let branch = BranchReader {
            db: Arc::clone(&parts.db),
            blobs: Arc::clone(&parts.blobs),
            branch: Branch::at(Some(parts.turn)),
            deadline: parts.store_deadline,
        };
        Self {
            branch,
            requests: parts.requests,
            db: parts.db,
            live: parts.live,
            turn: parts.turn,
            item: parts.item,
            operations: parts.operations,
            folder: parts.folder,
            changes: parts.changes,
            environment: parts.environment,
            spools: parts.spools,
            blobs: parts.blobs,
            files: parts.files,
            cancel,
            store_deadline: parts.store_deadline,
            round: AtomicU32::new(1),
            tool: Mutex::new(BTreeMap::new()),
            slots: parts.slots,
            writer: parts.writer,
            summary: Mutex::new(None),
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

    /// What the turn does now: its summary, or its round.
    fn progress_of(&self) -> ProgressOf {
        let summary = *self.summary.lock().unwrap_or_else(PoisonError::into_inner);
        match summary {
            Some(summary) => ProgressOf::Summary(summary),
            None => ProgressOf::Turn(self.turn, self.round.load(Ordering::Relaxed)),
        }
    }

    fn set_summary(&self, summary: Option<SummaryId>) {
        *self.summary.lock().unwrap_or_else(PoisonError::into_inner) = summary;
    }

    /// Awaits `wait`. When it does not finish at once, publishes `phase` and gives up the
    /// place at the model server.
    async fn report_wait<F: Future>(&self, wait: F, phase: TurnPhase) -> F::Output {
        when_pending(wait, || {
            self.leave_model();
            self.live.progress(self.progress_of(), phase);
        })
        .await
    }

    /// Waits for a model slot and shows how long the queue is.
    async fn queue_at(&self, slots: &WorkSlots) -> Result<(), turn_engine::Error> {
        let of = self.progress_of();
        let waits = |phase| self.live.progress(of, phase);
        let granted = slots.next_request(&waits).await;
        granted.map_err(|source| {
            turn_engine::Error::port("the master takes no model requests", source)
        })
    }

    /// Gives up the slot and the place at the model server at once: the turn waits for something
    /// else or has ended. The next round joins the queue again.
    pub(crate) fn leave_model(&self) {
        self.slots.leave_model();
    }

    /// Commits `fact`. A refusal after the turn was cut off yields once, so the engine
    /// polls its cancellation before it reads the refusal as a failure.
    async fn commit_fact(&self, fact: TurnFact) -> Result<(), turn_engine::Error> {
        let committed = self
            .ask(|reply| ChildRequest::Commit(Box::new(fact), reply))
            .await;
        if committed.is_err() && self.cancel.is_cancelled() {
            tokio::task::yield_now().await;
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

impl ContextReads for ActorTurnPort {
    fn read_context(
        &self,
        thinking: ThinkingRead,
    ) -> BoxFuture<'_, Result<ContextView, turn_engine::Error>> {
        self.branch.read_context(thinking)
    }

    fn parent_end(
        &self,
        turn: TurnId,
    ) -> BoxFuture<'_, Result<Option<ParentEnd>, turn_engine::Error>> {
        self.branch.parent_end(turn)
    }

    fn read_blob(
        &self,
        blob: BlobRef,
        max_bytes: usize,
    ) -> BoxFuture<'_, Result<Option<Vec<u8>>, turn_engine::Error>> {
        self.branch.read_blob(blob, max_bytes)
    }
}

impl agent::Hold for ActorTurnPort {
    fn give_back(&self) {
        self.slots.give_back();
    }

    fn take(&self) -> BoxFuture<'_, Result<(), agent::Error>> {
        Box::pin(async move {
            let take = self.report_wait(self.slots.take_active(), TurnPhase::WaitingForResource);
            take.await.map_err(|source| {
                agent::Error::new_with_source(
                    agent::ErrorKind::Internal,
                    "the session cannot go on",
                    Some(Box::new(source)),
                )
            })?;
            self.live
                .progress(self.progress_of(), TurnPhase::RunningTool);
            Ok(())
        })
    }
}

impl TurnPort for ActorTurnPort {
    fn turn_slot(&self) -> &dyn agent::Hold {
        self
    }

    fn open_script(
        &self,
        parent: ToolCallId,
    ) -> BoxFuture<'_, Result<Box<dyn turn_engine::ScriptResources>, turn_engine::Error>> {
        Box::pin(async move {
            Ok(Box::new(script::Resources::new(self, parent).await?)
                as Box<dyn turn_engine::ScriptResources>)
        })
    }

    fn cancel_approval(
        &self,
        approval: ApprovalId,
        reason: ApprovalCancel,
    ) -> BoxFuture<'_, Result<(), turn_engine::Error>> {
        Box::pin(self.ask(move |reply| ChildRequest::CancelApproval(approval, reason, reply)))
    }

    fn child_digest(
        &self,
        parent: ToolCallId,
    ) -> BoxFuture<'_, Result<session::re_exports::ChildDigest, turn_engine::Error>> {
        Box::pin(self.ask(move |reply| ChildRequest::ChildDigest(parent, reply)))
    }

    fn command_environment(&self) -> BoxFuture<'_, EnvironmentAnswer> {
        self.environment.acquire()
    }

    fn start_child(
        &self,
        fact: TurnFact,
        environment: Option<CommandEnvironment>,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<(), turn_engine::Error>> {
        Box::pin(async move {
            let TurnFact::ToolCallStarted { tool_call, .. } = fact else {
                return Err(port_error("invalid child start"));
            };
            self.start_tool(tool_call, fact, environment, &cancel).await
        })
    }

    fn commit(&self, fact: TurnFact) -> BoxFuture<'_, Result<(), turn_engine::Error>> {
        Box::pin(async move {
            match fact {
                TurnFact::RoundStarted { .. } => {
                    if self.operations.has_unresolved() {
                        return Err(port_error("physical cleanup remains unresolved"));
                    }
                    let committed = self.commit_fact(fact).await;
                    if committed.is_err() {
                        self.slots.end_request();
                    }
                    committed
                }
                TurnFact::RoundCompleted { .. } => {
                    let committed = self.commit_fact(fact).await;
                    self.slots.end_request();
                    committed
                }
                TurnFact::SummaryStarted(ref start) => {
                    let summary = start.summary;
                    self.commit_fact(fact).await?;
                    self.set_summary(Some(summary));
                    Ok(())
                }
                TurnFact::SummaryEnded { .. } => {
                    self.commit_fact(fact).await?;
                    self.set_summary(None);
                    // The run is over, so nothing may show it as running any more.
                    self.live
                        .progress(self.progress_of(), TurnPhase::WaitingForModel);
                    Ok(())
                }
                TurnFact::ToolCallRequested { .. } => self.request_tool(fact).await,
                TurnFact::ToolCallStarted { tool_call, .. } => {
                    self.start_tool(tool_call, fact, None, &self.cancel).await
                }
                TurnFact::ToolCallCompleted { tool_call, .. } => {
                    self.complete_tool(tool_call, fact).await
                }
                fact => self.commit_fact(fact).await,
            }
        })
    }

    fn delta(&self, delta: TurnDelta) {
        match delta {
            TurnDelta::Block { block, text } => self.live.delta(block, &text),
            TurnDelta::Phase { round, phase } => {
                match phase {
                    TurnPhase::WaitingForModel => self.slots.request_sent(),
                    TurnPhase::Streaming => self.slots.answer_began(),
                    _ => {}
                }
                self.live
                    .progress(ProgressOf::Turn(self.turn, round), phase);
            }
            TurnDelta::SummaryPhase { summary, phase } => {
                if phase == TurnPhase::WaitingForModel {
                    // Only the one that has a slot writes the summary.
                    let either = self.writer.iter().chain([&*self.slots]);
                    either.for_each(WorkSlots::request_sent);
                }
                self.live.progress(ProgressOf::Summary(summary), phase);
            }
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

    fn wait_for_model(&self, round: u32) -> BoxFuture<'_, Result<(), turn_engine::Error>> {
        Box::pin(async move {
            self.round.store(round, Ordering::Relaxed);
            self.queue_at(&self.slots).await
        })
    }

    fn wait_for_writer(&self) -> BoxFuture<'_, Result<(), turn_engine::Error>> {
        Box::pin(async move {
            match &self.writer {
                Some(writer) => self.queue_at(writer).await,
                None => Err(port_error("the turn has no other writer")),
            }
        })
    }

    fn leave_writer(&self) {
        if let Some(writer) = &self.writer {
            writer.leave_model();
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
            self.slot().entry(tool_call).or_default().spool = Some(Arc::clone(&spool));
            Ok(Box::new(SpoolHandle(spool)) as Box<dyn OutputSpool>)
        })
    }
}

pub(crate) fn port_error(message: &'static str) -> turn_engine::Error {
    turn_engine::Error::port(message, crate::Error::unavailable())
}
