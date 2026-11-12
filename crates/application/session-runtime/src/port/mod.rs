//! The actor side of `tau_turn_engine::TurnPort`, run inside the turn's child task.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    fmt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use agent::{BlobSink, BoundedRead, WorkspaceHandle, re_exports::BoxFuture};
use session::{
    BranchLimits, BranchView, Policy, SessionDb,
    re_exports::{ItemId, ProfileId, TurnId},
};
use tokio::{sync::mpsc, sync::oneshot, time::timeout};
use turn_engine::{ApprovalVerdict, ApprovalWait, TurnDelta, TurnFact, TurnPort};
use work_queue::ResourceRequest;

use crate::{MasterResources, ResourcePermit, live::Live};

type EngineReply<T> = oneshot::Sender<Result<T, turn_engine::Error>>;

/// What the child asks of the actor; each is answered after the actor's step.
pub(crate) enum ChildRequest {
    Commit(TurnFact, EngineReply<()>),
    DeliverSteer(u32, EngineReply<Vec<ItemId>>),
    PendingSteer(EngineReply<Vec<ItemId>>),
    ReadPolicy(EngineReply<Policy>),
    AwaitApproval(ApprovalWait, EngineReply<ApprovalVerdict>),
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
            Self::AwaitApproval(wait, _) => {
                formatter.debug_tuple("AwaitApproval").field(wait).finish()
            }
        }
    }
}

/// A request tagged with its turn, so a finished turn's leftovers are dropped.
pub(crate) type ChildMessage = (TurnId, ChildRequest);

/// The turn's view of its actor.
pub(crate) struct ActorTurnPort {
    pub(crate) requests: mpsc::Sender<ChildMessage>,
    pub(crate) db: Arc<dyn SessionDb>,
    pub(crate) live: Arc<Live>,
    pub(crate) turn: TurnId,
    pub(crate) profile: ProfileId,
    pub(crate) resources: Arc<dyn MasterResources>,
    pub(crate) store_deadline: Duration,
    pub(crate) resource_wait: Duration,
    /// `model(profile)`, held from `RoundStarted` to its `RoundCompleted`.
    pub(crate) model_permit: Mutex<Option<ResourcePermit>>,
}

impl ActorTurnPort {
    async fn ask<T>(
        &self,
        request: impl FnOnce(EngineReply<T>) -> ChildRequest,
    ) -> Result<T, turn_engine::Error> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send((self.turn, request(reply)))
            .await
            .map_err(|_closed| port_error("session actor stopped"))?;
        answer
            .await
            .map_err(|_dropped| port_error("session actor stopped"))?
    }

    fn set_permit(&self, permit: Option<ResourcePermit>) {
        *self
            .model_permit
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = permit;
    }
}

impl TurnPort for ActorTurnPort {
    fn commit(&self, fact: TurnFact) -> BoxFuture<'_, Result<(), turn_engine::Error>> {
        Box::pin(async move {
            let round_ends = matches!(fact, TurnFact::RoundCompleted { .. });
            if matches!(fact, TurnFact::RoundStarted { .. }) {
                let request = ResourceRequest::model(self.profile);
                let permit = timeout(self.resource_wait, self.resources.acquire(request))
                    .await
                    .map_err(|_elapsed| turn_engine::Error::resource_busy())?
                    .map_err(|source| turn_engine::Error::port("model slot unavailable", source))?;
                self.set_permit(Some(permit));
            }
            let committed = self.ask(|reply| ChildRequest::Commit(fact, reply)).await;
            if round_ends || committed.is_err() {
                self.set_permit(None);
            }
            committed
        })
    }

    fn delta(&self, delta: TurnDelta) {
        match delta {
            TurnDelta::Block { block, text } => self.live.delta(block, &text),
            TurnDelta::Phase { round, phase } => self.live.progress(self.turn, round, phase),
            // Tool argument and output deltas are P4.
            TurnDelta::ToolArgs { .. } | TurnDelta::ToolOutput { .. } => {}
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
        wait: ApprovalWait,
    ) -> BoxFuture<'_, Result<ApprovalVerdict, turn_engine::Error>> {
        Box::pin(self.ask(move |reply| ChildRequest::AwaitApproval(wait, reply)))
    }
}

fn port_error(message: &'static str) -> turn_engine::Error {
    turn_engine::Error::port(message, crate::Error::unavailable())
}

/// No worktree before P4: every file operation is refused.
#[derive(Debug)]
pub(crate) struct NoWorkspace {
    root: PathBuf,
}

impl NoWorkspace {
    pub(crate) fn new() -> Self {
        Self {
            root: PathBuf::new(),
        }
    }
}

impl WorkspaceHandle for NoWorkspace {
    fn root(&self) -> &Path {
        &self.root
    }

    fn read_file<'a>(
        &'a self,
        _path: &'a Path,
        _limit: u64,
    ) -> BoxFuture<'a, Result<BoundedRead, agent::Error>> {
        Box::pin(async { Err(no_workspace()) })
    }

    fn write_file<'a>(
        &'a self,
        _path: &'a Path,
        _contents: &'a [u8],
    ) -> BoxFuture<'a, Result<(), agent::Error>> {
        Box::pin(async { Err(no_workspace()) })
    }
}

/// No tool output blobs before P4.
#[derive(Debug)]
pub(crate) struct NoBlobSink;

impl BlobSink for NoBlobSink {
    fn put<'a>(
        &'a self,
        _media_type: &'a str,
        _bytes: Vec<u8>,
    ) -> BoxFuture<'a, Result<agent::BlobRef, agent::Error>> {
        Box::pin(async {
            Err(agent::Error::new(
                agent::ErrorKind::Blobs,
                "tool blobs are not available",
            ))
        })
    }
}

fn no_workspace() -> agent::Error {
    agent::Error::new(agent::ErrorKind::Workspace, "no workspace is prepared")
}
