//! The session actor: one supervised task, the single writer of its database.
use crate::prelude::*;

use std::{collections::BTreeMap, fmt, future::Future, sync::Arc, time::Duration};

use event_records::{self as records, EventBody, EventKind};
use runtime_base::CancellationToken;
use session::{
    CommitReceipt, Lease, PlannedCommit, Session, SessionCommit, SessionDb, SessionKey,
    re_exports::{ApprovalId, Timestamp},
};
use tokio::{sync::mpsc, time::timeout};
use work_queue::Actor;

use crate::{
    ActorConfig, ApprovalNotice, ResourcePermit, SessionPorts, TurnEndNotice, WaitingPlan,
    context_usage::UsageFeed,
    handle::{Control, Work},
    ids::OsIds,
    live::Live,
    port::ChildMessage,
    project_folder::FolderLock,
    publish::Publisher,
};

use approval::Waiter;
use background::BackgroundJob;
use summary::SummaryChild;
use turn::{Admission, TurnChild};
use workspace::WorkspaceJob;

mod approval;
mod archive;
mod background;
mod close;
mod collect;
mod control;
mod facts;
mod open;
mod proposal;
mod queue;
mod run;
mod spill;
mod spools;
mod summary;
mod turn;
mod usage;
mod work;
mod workspace;

/// Fault hooks for in-crate tests; production actors never set them.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Faults {
    /// The turn child ignores its cancellation once the engine returned.
    pub(crate) hang_after_turn: bool,
    /// Replaces the policy's approval timeout for the wait; the row keeps the policy's.
    pub(crate) approval_timeout: Option<Duration>,
}

/// One session's actor. Built by [`SessionActor::open`], driven by [`SessionActor::run`].
pub struct SessionActor {
    key: SessionKey,
    config: ActorConfig,
    ports: SessionPorts,
    db: Arc<dyn SessionDb>,
    lease: Lease,
    session: Session,
    publisher: Publisher,
    live: Arc<Live>,
    usage: UsageFeed,
    control: mpsc::Receiver<Control>,
    work: mpsc::Receiver<Work>,
    child_tx: mpsc::Sender<ChildMessage>,
    child_rx: mpsc::Receiver<ChildMessage>,
    token: CancellationToken,
    folder: FolderLock,
    turn: Option<TurnChild>,
    summary: Option<SummaryChild>,
    job: Option<WorkspaceJob>,
    background: Option<BackgroundJob>,
    admission: Option<Admission>,
    /// `session-active`, held while any item runs or is being admitted.
    active: Option<ResourcePermit>,
    approvals: BTreeMap<ApprovalId, Waiter>,
    /// Spools of open blocks whose text outgrew the in-memory buffer.
    block_spools: BTreeMap<session::re_exports::BlockId, spill::BlockSpool>,
    accepting: bool,
    /// The archive gate: closed, every work command fails `Archived`.
    archived: bool,
    ids: OsIds,
    #[cfg(test)]
    faults: Faults,
}

impl fmt::Debug for SessionActor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionActor")
            .field("session_id", &self.key.session_id)
            .field("fence", &self.lease.fence())
            .field("turn", &self.turn.is_some())
            .field("summary", &self.summary.is_some())
            .field("job", &self.job.is_some())
            .field("background", &self.background.is_some())
            .field("archived", &self.archived)
            .finish_non_exhaustive()
    }
}

/// Bounds one session-store operation and translates its result into actor errors.
///
/// Store operations are cancel-safe at the actor boundary: a timeout or cancellation drops
/// the future and leaves the caller to apply the operation's documented atomicity contract.
pub(crate) async fn bounded_store<T>(
    deadline: Duration,
    operation: impl Future<Output = Result<T, session::Error>>,
    message: &'static str,
) -> Result<T, Error> {
    timeout(deadline, operation)
        .await
        .map_err(|_elapsed| Error::timeout())?
        .map_err(|source| Error::session(source, message))
}

impl SessionActor {
    /// Commits a planned transaction, then adopts its state, wakes approval waiters and
    /// publishes it.
    ///
    /// In-memory state changes only after `COMMIT` returned (S3-1 §5.3).
    async fn commit(&mut self, planned: PlannedCommit) -> Result<CommitReceipt, Error> {
        let (commit, next) = planned.into_parts();
        let decoded = Decoded::of(&commit);
        let receipt = bounded_store(
            self.config.parts().store_op_deadline,
            self.db.commit(&self.lease, commit),
            "session commit failed",
        )
        .await?;
        self.session = next;
        if let Some(change_seq) = receipt.change_seqs.iter().max() {
            self.publisher.queue_changed(*change_seq);
        }
        let tree = self.session.state().tree();
        let last = decoded.ends.into_iter().rev().find_map(|(turn_id, end)| {
            tree.turn(turn_id).map(|turn| TurnEndNotice {
                turn_id,
                item_id: turn.item_id,
                end,
            })
        });
        for resolved in &decoded.resolved {
            self.wake_approval(resolved);
        }
        if let Some(summary) = self.session.summary() {
            let waiting = self.session.waiting_plan().map(WaitingPlan::from);
            self.publisher
                .committed(summary, waiting, last, decoded.approvals);
        }
        if decoded.context_moved {
            self.measure_usage()?;
        }
        Ok(receipt)
    }

    /// Bounds a store read by `store_op_deadline`.
    async fn read<T>(
        &self,
        read: impl Future<Output = Result<T, session::Error>>,
        message: &'static str,
    ) -> Result<T, Error> {
        bounded_store(self.config.parts().store_op_deadline, read, message).await
    }

    /// Drops `session-active` once nothing runs or waits for admission.
    fn release_idle(&mut self) {
        if self.turn.is_none()
            && self.summary.is_none()
            && self.job.is_none()
            && self.background.is_none()
            && self.admission.is_none()
        {
            self.active = None;
        }
    }
}

/// What the actor reacts to in a commit, read before it is handed to the store.
#[derive(Default)]
struct Decoded {
    ends: Vec<(session::re_exports::TurnId, session::TurnEnd)>,
    resolved: Vec<records::ApprovalResolved>,
    approvals: Vec<ApprovalNotice>,
    /// The next request reads something else than before, or another model reads it.
    context_moved: bool,
}

impl Decoded {
    fn of(commit: &SessionCommit) -> Self {
        let mut decoded = Self::default();
        for event in commit.events() {
            let record = event.record.record();
            decoded.context_moved |= matches!(
                record.kind(),
                EventKind::MODEL_CALL_STARTED
                    | EventKind::MODEL_CALL_COMPLETED
                    | EventKind::STEER_DELIVERED
                    | EventKind::TURN_FINISHED
                    | EventKind::ACTIVE_BRANCH_SET
                    | EventKind::POLICY_SET
                    | EventKind::CONTEXT_ROOT_CREATED
                    | EventKind::CONTEXT_ROOT_SELECTED
            );
            match record.decode_body() {
                Ok(EventBody::TurnFinished(body)) => {
                    if let Ok(finished) = session::TurnFinished::try_from(*body) {
                        decoded.ends.push((finished.turn_id, finished.end));
                    }
                }
                Ok(EventBody::ApprovalRequested(body)) => {
                    decoded.approvals.push(ApprovalNotice::Requested {
                        approval_id: body.approval_id,
                        turn_id: body.turn_id,
                        tool_call_id: body.tool_call_id,
                        tool_name: body.tool_name.as_str().to_owned(),
                        args_preview: body.args_preview.as_str().to_owned(),
                    });
                }
                Ok(EventBody::ApprovalResolved(body)) => {
                    decoded.approvals.push(ApprovalNotice::Resolved {
                        approval_id: body.approval_id,
                        outcome: body.outcome,
                        by: actor_of(record.actor()),
                    });
                    decoded.resolved.push(*body);
                }
                // A script's result is in the next request, those of its calls are not.
                Ok(EventBody::ToolCallCompleted(body)) => {
                    decoded.context_moved |= body.child_digest.is_some();
                }
                _ => {}
            }
        }
        decoded
    }
}

pub(crate) fn actor_of(actor: records::Actor) -> Actor {
    match actor {
        records::Actor::Master => Actor::Master,
        records::Actor::Device(device) => Actor::Device(device),
    }
}

pub(crate) fn now() -> Result<Timestamp, Error> {
    Timestamp::now().map_err(|source| session_runtime_err!(Internal, "clock unavailable", source))
}

pub(crate) fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
