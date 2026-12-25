//! Status and index publication (S3-1 §2.3, S3-3 §8.6) and the durable commit notifier.
use crate::prelude::*;

use std::collections::BTreeMap;

use session::{
    PlanHead, Session, SessionStatus, SessionSummary, SummaryChoiceRecord, TurnEnd,
    re_exports::{
        ApprovalId, ApprovalOutcome, BoundedText, EventSeq, ItemId, PlanId, SessionId,
        SummaryChoiceId, ToolCallId, TurnId,
    },
};
use tokio::sync::{broadcast, watch};
use work_queue::Actor;

use crate::queue_feed::QueueHead;

/// A durable wake-up; subscribers read the data from the store.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Notice {
    /// Events up to `head` are committed.
    Committed { head: EventSeq },
    /// The actor closed cleanly; no further commit follows.
    Closed,
}

/// The core-derived status as last committed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StatusView {
    /// The status.
    pub status: SessionStatus,
    /// The head it reflects.
    pub head_seq: EventSeq,
    /// The summary version it reflects.
    pub summary_version: u64,
    /// Number of unresolved approvals.
    pub pending_approval_count: u32,
    /// Oldest unresolved approval in request order.
    pub pending_approval: Option<ApprovalId>,
    /// The plan on the active branch that waits for an answer.
    pub waiting_plan: Option<PlanId>,
    /// The open question which model writes a summary.
    pub pending_choice: Option<SummaryChoiceId>,
}

/// The last turn that ended, for the attention feed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TurnEndNotice {
    /// The turn.
    pub turn_id: TurnId,
    /// Its item.
    pub item_id: ItemId,
    /// How it ended.
    pub end: TurnEnd,
}

/// The last approval change, the attention feed's approval source (S3-1 §2.9).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApprovalNotice {
    /// A call waits for an answer; the session is `awaiting_approval`.
    Requested {
        /// The approval.
        approval_id: ApprovalId,
        /// The turn holding the pending call.
        turn_id: TurnId,
        /// The waiting call.
        tool_call_id: ToolCallId,
        /// The tool.
        tool_name: String,
        /// The arguments, at most 2 KiB.
        args_preview: String,
    },
    /// The approval was resolved; every client learns the outcome and who chose it.
    Resolved {
        /// The approval.
        approval_id: ApprovalId,
        /// How it ended.
        outcome: ApprovalOutcome,
        /// Who resolved it; `Master` for a timeout, a restart or a Stop by the master.
        by: Actor,
    },
}

/// The plan of the active branch that waits for a decision.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WaitingPlan {
    /// The plan.
    pub plan_id: PlanId,
    /// Its title.
    pub title: String,
}

impl From<&PlanHead> for WaitingPlan {
    fn from(head: &PlanHead) -> Self {
        Self {
            plan_id: head.plan_id,
            title: head.title.as_str().to_owned(),
        }
    }
}

/// The open question which model writes a summary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenChoice {
    /// The question.
    pub choice_id: SummaryChoiceId,
    /// The model that read the conversation last.
    pub old_model: BoundedText<128>,
    /// The model it does not fit.
    pub new_model: BoundedText<128>,
}

impl From<&SummaryChoiceRecord> for OpenChoice {
    fn from(record: &SummaryChoiceRecord) -> Self {
        Self {
            choice_id: record.choice_id,
            old_model: record.question.old.model.clone(),
            new_model: record.question.new.model.clone(),
        }
    }
}

/// What waits for a person besides approvals.
#[derive(Clone, Debug, Default)]
pub(crate) struct Waiting {
    pub(crate) plan: Option<WaitingPlan>,
    pub(crate) choice: Option<OpenChoice>,
}

impl Waiting {
    pub(crate) fn of(session: &Session) -> Self {
        let choice = session.state().choices().pending();
        Self {
            plan: session.waiting_plan().map(WaitingPlan::from),
            choice: choice.map(OpenChoice::from),
        }
    }
}

/// A summary refresh for the catalog, sent after each commit that bumped
/// `summary_version`. Only the newest is kept: updates coalesce.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IndexUpdate {
    /// The session.
    pub session_id: SessionId,
    /// The committed `session_state` image.
    pub summary: SessionSummary,
    /// The most recent turn end the actor committed, if any since it opened.
    pub last_turn: Option<TurnEndNotice>,
    /// The most recent resolution the actor committed, if any; always a Resolved notice.
    pub last_approval: Option<ApprovalNotice>,
    /// Oldest unresolved approval in request order, always a Requested notice.
    pub oldest_pending: Option<ApprovalNotice>,
    /// The plan that waits, also while a turn or a queued message still keeps it closed.
    pub waiting_plan: Option<WaitingPlan>,
    /// The question that waits for an answer.
    pub open_choice: Option<OpenChoice>,
}

/// Watches the status. Cheap to clone.
#[derive(Clone, Debug)]
pub struct StatusWatch(watch::Receiver<StatusView>);

impl StatusWatch {
    /// Returns the latest status.
    pub fn current(&self) -> StatusView {
        *self.0.borrow()
    }

    /// Waits for a status newer than the last one seen here and returns it.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unavailable`] once the actor has stopped.
    ///
    /// # Cancellation
    ///
    /// Cancel-safe; no deadline, select against the caller's own.
    pub async fn changed(&mut self) -> Result<StatusView, Error> {
        self.0
            .changed()
            .await
            .map_err(|_closed| Error::unavailable())?;
        Ok(*self.0.borrow_and_update())
    }
}

/// Watches index updates for master-runtime's catalog writer. Cheap to clone.
#[derive(Clone, Debug)]
pub struct IndexWatch(watch::Receiver<IndexUpdate>);

impl IndexWatch {
    /// Returns the newest update.
    pub fn current(&self) -> IndexUpdate {
        self.0.borrow().clone()
    }

    /// Waits for an update newer than the last one seen here and returns it.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unavailable`] once the actor has stopped; [`Self::current`] still
    /// holds its final summary.
    ///
    /// # Cancellation
    ///
    /// Cancel-safe; no deadline, select against the caller's own.
    pub async fn changed(&mut self) -> Result<IndexUpdate, Error> {
        self.0
            .changed()
            .await
            .map_err(|_closed| Error::unavailable())?;
        Ok(self.0.borrow_and_update().clone())
    }
}

/// The actor's publication side.
#[derive(Debug)]
pub(crate) struct Publisher {
    notices: broadcast::Sender<Notice>,
    queue: watch::Sender<QueueHead>,
    status: watch::Sender<StatusView>,
    index: watch::Sender<IndexUpdate>,
    last_turn: Option<TurnEndNotice>,
    last_approval: Option<ApprovalNotice>,
    pending: BTreeMap<ApprovalId, ApprovalNotice>,
}

impl Publisher {
    pub(crate) fn new(
        capacity: usize,
        session_id: SessionId,
        summary: &SessionSummary,
        waiting: Waiting,
        queue_head: u64,
    ) -> Self {
        let (notices, _) = broadcast::channel(capacity);
        let (queue, _) = watch::channel(QueueHead {
            change_seq: queue_head,
            closed: false,
        });
        let (status, _) = watch::channel(status_of(summary, waiting.plan.as_ref()));
        let (index, _) = watch::channel(IndexUpdate {
            session_id,
            summary: summary.clone(),
            last_turn: None,
            last_approval: None,
            oldest_pending: None,
            waiting_plan: waiting.plan,
            open_choice: waiting.choice,
        });
        Self {
            notices,
            queue,
            status,
            index,
            last_turn: None,
            last_approval: None,
            pending: BTreeMap::new(),
        }
    }

    pub(crate) fn notices(&self) -> broadcast::Receiver<Notice> {
        self.notices.subscribe()
    }

    pub(crate) fn queue_head(&self) -> watch::Receiver<QueueHead> {
        self.queue.subscribe()
    }

    /// Publishes the newest queue position after a commit that wrote queue changes.
    pub(crate) fn queue_changed(&self, change_seq: u64) {
        self.queue.send_if_modified(|head| {
            let newer = change_seq > head.change_seq;
            head.change_seq = head.change_seq.max(change_seq);
            newer
        });
    }

    pub(crate) fn status(&self) -> StatusWatch {
        StatusWatch(self.status.subscribe())
    }

    pub(crate) fn index(&self) -> IndexWatch {
        IndexWatch(self.index.subscribe())
    }

    /// Publishes one commit: wake-ups first, then status and index when they moved.
    pub(crate) fn committed(
        &mut self,
        summary: &SessionSummary,
        waiting: Waiting,
        turn: Option<TurnEndNotice>,
        approvals: Vec<ApprovalNotice>,
    ) {
        let _no_receivers = self.notices.send(Notice::Committed {
            head: summary.head.seq(),
        });
        if turn.is_some() {
            self.last_turn = turn;
        }
        let approval_changed = !approvals.is_empty();
        // A later request must not hide a resolution the catalog has not read yet.
        let mut resolved = approvals
            .iter()
            .rev()
            .filter(|notice| matches!(notice, ApprovalNotice::Resolved { .. }));
        if let Some(notice) = resolved
            .clone()
            .find(|notice| {
                !matches!(
                    notice,
                    ApprovalNotice::Resolved {
                        outcome: ApprovalOutcome::Interrupted,
                        ..
                    }
                )
            })
            .or_else(|| resolved.next())
        {
            self.last_approval = Some(notice.clone());
        }
        for approval in approvals {
            match &approval {
                ApprovalNotice::Requested { approval_id, .. } => {
                    self.pending.insert(*approval_id, approval.clone());
                }
                ApprovalNotice::Resolved { approval_id, .. } => {
                    self.pending.remove(approval_id);
                }
            }
        }
        let oldest_pending = summary
            .pending_approval
            .and_then(|id| self.pending.get(&id).cloned());
        self.status.send_if_modified(|current| {
            let next = status_of(summary, waiting.plan.as_ref());
            let changed = *current != next;
            *current = next;
            changed
        });
        let last_turn = self.last_turn.clone();
        let last_approval = self.last_approval.clone();
        self.index.send_if_modified(|current| {
            let newer = summary.summary_version > current.summary.summary_version;
            if newer || approval_changed {
                current.summary = summary.clone();
                current.last_turn = last_turn;
                current.last_approval = last_approval;
                current.oldest_pending = oldest_pending;
                current.waiting_plan = waiting.plan;
                current.open_choice = waiting.choice;
            }
            newer || approval_changed
        });
    }

    pub(crate) fn closed(&self) {
        let _no_receivers = self.notices.send(Notice::Closed);
        self.queue.send_modify(|head| head.closed = true);
    }
}

fn status_of(summary: &SessionSummary, waiting: Option<&WaitingPlan>) -> StatusView {
    StatusView {
        status: summary.status,
        head_seq: summary.head.seq(),
        summary_version: summary.summary_version,
        pending_approval_count: summary.pending_approval_count,
        pending_approval: summary.pending_approval,
        waiting_plan: waiting.map(|plan| plan.plan_id),
        pending_choice: summary.pending_choice,
    }
}
