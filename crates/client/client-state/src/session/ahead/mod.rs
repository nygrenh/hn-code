//! The overlay of approvals and the running script beyond the verified head (S3-2 §5.5).
//!
//! It never moves the cursor or satisfies validation. Sequences decide what it may say:
//! the projection owns everything up to the verified head.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::HashSet;
use std::sync::Arc;

use id_base::{ApprovalId, ToolCallId};

use super::SessionModel;
use crate::view::{
    AheadApproval, AheadView, ApprovalState, ApprovalSummaryView, SessionStatus, SyncState,
};
use crate::wire::script::OpenScript;

/// Commits after which the running script is read again though its status stayed the same.
const OPEN_REREAD_EVENTS: u64 = 32;

/// A read of the overlay, tied to the subscription it was made for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AheadRead {
    /// Waiting approvals; the state is at least as new as `through`.
    Approvals { through: u64 },
    /// The running script and its open calls.
    Open,
}

/// Which approvals waited at `through`; it says nothing about requests before `from`.
#[derive(Debug)]
struct Listing {
    from: u64,
    through: u64,
    waiting: HashSet<ApprovalId>,
    oldest: Option<ApprovalId>,
}

impl Listing {
    /// Whether the listing already shows what a report counts.
    fn tells(&self, (count, oldest): Report) -> bool {
        let listed = u32::try_from(self.waiting.len()).unwrap_or(u32::MAX);
        if self.from > 0 {
            count > listed
        } else {
            count == listed && oldest == self.oldest
        }
    }
}

/// How many approvals the master says wait, and the oldest.
type Report = (u32, Option<ApprovalId>);

/// Overlay bookkeeping of one session.
#[derive(Debug, Default)]
pub(crate) struct Ahead {
    /// Replies of an earlier generation are stale.
    generation: u32,
    reading: Option<AheadRead>,
    list_due: bool,
    open_due: bool,
    /// The status, waiting approvals and head the running script was last read for.
    open_for: Option<(SessionStatus, u32, u64)>,
    /// The latest report that arrived during a read.
    report: Option<Report>,
    listing: Option<Listing>,
    /// Answers learned before the chain told them.
    closed: HashSet<ApprovalId>,
}

impl Ahead {
    /// Whether the approval requested at `seq` is known to be answered.
    pub(super) fn answered(&self, id: ApprovalId, seq: u64) -> bool {
        self.closed.contains(&id)
            || self.listing.as_ref().is_some_and(|listing| {
                (listing.from..=listing.through).contains(&seq) && !listing.waiting.contains(&id)
            })
    }

    /// The chain told the answer itself.
    pub(super) fn resolved(&mut self, id: ApprovalId) {
        self.closed.remove(&id);
    }

    /// Makes replies in flight stale.
    fn restart(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.reading = None;
        self.list_due = false;
        self.open_due = false;
        self.open_for = None;
        self.report = None;
    }

    /// Forgets the approval reads, due or in flight; the script's go on.
    fn drop_listing(&mut self) {
        if matches!(self.reading, Some(AheadRead::Approvals { .. })) {
            self.generation = self.generation.wrapping_add(1);
            self.reading = None;
        }
        self.list_due = false;
        self.report = None;
    }

    /// Reads the approvals unless the listing already tells `report`.
    fn compare(&mut self, report: Report) {
        if self.reading.is_some() {
            self.report = Some(report);
        } else if !self.listing.as_ref().is_some_and(|list| list.tells(report)) {
            self.list_due = true;
        }
    }
}

impl SessionModel {
    /// A new subscription replays; what is shown stays until its first read answers.
    pub(crate) fn catching_up(&mut self) {
        self.set_sync(SyncState::CatchingUp);
        self.ahead.restart();
    }

    /// Replay is done: the projection says everything from here on.
    pub(super) fn ahead_done(&mut self) {
        self.ahead.restart();
        self.ahead.listing = None;
        self.view.ahead = None;
    }

    /// The connection is gone, and with it any knowledge of what still waits.
    pub(crate) fn ahead_lost(&mut self) {
        self.ahead.restart();
        self.view.ahead = None;
    }

    /// The master reports `count` waiting approvals: reads them when that is news.
    pub(crate) fn expect_waiting(&mut self, count: u32, oldest: Option<ApprovalId>) {
        if count > 0 && self.behind() {
            self.ahead.compare((count, oldest));
        }
    }

    /// Approvals wait, but not how many: reads them.
    pub(crate) fn expect_some_waiting(&mut self) {
        self.ahead.list_due |= self.behind();
    }

    /// The master reports `status`: reads what runs when that is news.
    pub(crate) fn expect_running(&mut self, status: SessionStatus, waiting: u32) {
        let active = matches!(
            status,
            SessionStatus::Running | SessionStatus::AwaitingApproval
        );
        if !active {
            self.ahead.open_due = false;
            self.ahead.open_for = None;
            self.show_ahead(|ahead| {
                ahead.script = None;
                ahead.children.clear();
                ahead.children_omitted = 0;
            });
            return;
        }
        let head = self.view.server_head_seq;
        let known = self.ahead.open_for.is_some_and(|(at, count, seq)| {
            (at, count) == (status, waiting) && head.saturating_sub(seq) < OPEN_REREAD_EVENTS
        });
        if self.behind() && !known {
            self.ahead.open_for = Some((status, waiting, head));
            self.ahead.open_due = true;
        }
    }

    fn behind(&self) -> bool {
        self.view.sync == SyncState::CatchingUp && self.view.server_head_seq > self.view.head_seq
    }

    /// Nothing waited at `through`.
    pub(super) fn nothing_waits(&mut self, through: u64) {
        let known = self.ahead.listing.as_ref().map_or(0, |list| list.through);
        if self.view.sync != SyncState::CatchingUp || through < known {
            return;
        }
        self.ahead.drop_listing();
        self.ahead.listing = Some(Listing {
            from: 0,
            through,
            waiting: HashSet::new(),
            oldest: None,
        });
        self.show_ahead(|ahead| {
            ahead.approvals.clear();
            ahead.more = false;
        });
        self.settle_answered();
    }

    /// Someone answered `id`. Returns whether that changed what is shown.
    pub(crate) fn close_approval(&mut self, id: ApprovalId) -> bool {
        let told = self.approval_ids.contains(&id) && !self.waits(id);
        if self.view.sync == SyncState::Live || told || !self.ahead.closed.insert(id) {
            return false;
        }
        self.settle_answered();
        if let Some(ahead) = &mut self.view.ahead {
            Arc::make_mut(ahead).approvals.retain(|row| row.id != id);
        }
        self.prune_ahead();
        true
    }

    fn waits(&self, id: ApprovalId) -> bool {
        self.view
            .pending_approvals()
            .any(|(_, _, approval)| approval.id == id)
    }

    /// The next overlay read; the caller sends it.
    pub(crate) const fn ahead_due(&self) -> bool {
        self.ahead.reading.is_none() && (self.ahead.list_due || self.ahead.open_due)
    }

    /// Takes the due read with the generation its reply must carry.
    pub(crate) fn take_ahead(&mut self) -> Option<(u32, AheadRead)> {
        if !self.ahead_due() {
            return None;
        }
        let read = if std::mem::take(&mut self.ahead.list_due) {
            AheadRead::Approvals {
                through: self.view.server_head_seq,
            }
        } else {
            self.ahead.open_due = false;
            AheadRead::Open
        };
        self.ahead.reading = Some(read);
        Some((self.ahead.generation, read))
    }

    /// Whether a reply belongs to the read in flight; ends that read.
    pub(crate) fn finish_ahead(&mut self, generation: u32) -> bool {
        let current = self.ahead.reading.is_some() && self.ahead.generation == generation;
        if current {
            self.ahead.reading = None;
        }
        current
    }

    /// The read failed: a report asks again.
    pub(crate) fn ahead_failed(&mut self, generation: u32) {
        if self.ahead.reading == Some(AheadRead::Open) && self.ahead.generation == generation {
            self.ahead.open_for = None;
        }
        if self.finish_ahead(generation) {
            self.recheck();
        }
    }

    /// Looks at the report that arrived during the read.
    fn recheck(&mut self) {
        if let Some(report) = self.ahead.report.take() {
            self.ahead.compare(report);
        }
    }

    /// Applies a listing, newest first, whose state is at least as new as `through`.
    pub(crate) fn ahead_approvals(
        &mut self,
        through: u64,
        rows: Vec<ApprovalSummaryView>,
        next: Option<u64>,
    ) {
        let rows: Vec<_> = rows
            .into_iter()
            .filter(|row| row.session == self.view.session && row.state == ApprovalState::Pending)
            .collect();
        self.ahead.listing = Some(Listing {
            from: next.unwrap_or(0),
            through,
            waiting: rows.iter().map(|row| row.approval).collect(),
            oldest: rows.last().map(|row| row.approval),
        });
        self.recheck();
        self.settle_answered();
        let head = self.view.head_seq;
        let mut approvals: Vec<_> = rows
            .into_iter()
            .filter(|row| {
                row.requested_seq > head
                    && !self.approval_ids.contains(&row.approval)
                    && !self.ahead.closed.contains(&row.approval)
            })
            .map(|row| AheadApproval {
                id: row.approval,
                turn: row.turn,
                call: row.call,
                tool: row.tool,
                effects: row.effects,
                args_preview: row.args_preview,
                requested_seq: row.requested_seq,
                requested_at: row.requested_at,
            })
            .collect();
        approvals.sort_by_key(|row| row.requested_seq);
        let tag = approvals
            .last()
            .map_or(0, |row| row.requested_seq.max(through));
        self.show_ahead(|ahead| {
            ahead.tag = ahead.tag.max(tag);
            ahead.approvals = approvals;
            ahead.more = next.is_some();
        });
    }

    /// Applies what runs now; `None` when no script does.
    pub(crate) fn ahead_open(&mut self, open: Option<OpenScript>) {
        self.recheck();
        self.show_ahead(|ahead| match open {
            Some(open) => {
                ahead.tag = ahead.tag.max(open.head_seq);
                ahead.script = Some(Box::new(open.script));
                ahead.children = open.children;
                ahead.children_omitted = open.omitted;
            }
            None => {
                ahead.script = None;
                ahead.children.clear();
                ahead.children_omitted = 0;
            }
        });
    }

    /// Changes the overlay, then drops what the verified head has reached.
    fn show_ahead(&mut self, change: impl FnOnce(&mut AheadView)) {
        let ahead = self.view.ahead.get_or_insert_with(Arc::default);
        change(Arc::make_mut(ahead));
        self.prune_ahead();
    }

    /// Whether `call` is known only from the overlay, so its live frames mean nothing yet.
    pub(crate) fn is_ahead(&self, call: ToolCallId) -> bool {
        self.view.ahead.as_ref().is_some_and(|ahead| {
            ahead.approvals.iter().any(|row| row.call == call)
                || ahead.script.as_ref().is_some_and(|row| row.call_id == call)
                || ahead.children.iter().any(|row| row.call_id == call)
        })
    }

    /// Drops what the verified head has reached.
    pub(super) fn prune_ahead(&mut self) {
        let head = self.view.head_seq;
        let Some(ahead) = &mut self.view.ahead else {
            return;
        };
        let reached = |ahead: &AheadView| {
            ahead.approvals.iter().any(|row| row.requested_seq <= head)
                || ahead
                    .script
                    .as_ref()
                    .is_some_and(|row| row.requested_seq <= head)
                || ahead.children.iter().any(|row| row.requested_seq <= head)
        };
        if reached(ahead) {
            let ahead = Arc::make_mut(ahead);
            ahead.approvals.retain(|row| row.requested_seq > head);
            ahead.script.take_if(|row| row.requested_seq <= head);
            ahead.children.retain(|row| row.requested_seq > head);
        }
        let nothing =
            ahead.approvals.is_empty() && ahead.script.is_none() && ahead.children.is_empty();
        if ahead.tag <= head || nothing {
            self.view.ahead = None;
        }
    }

    /// Takes projected cards out of the waiting ones when their answer is known.
    fn settle_answered(&mut self) {
        let answered: Vec<_> = self
            .view
            .pending_approval_index
            .iter()
            .filter_map(|(seq, (turn, call))| {
                let approval = self
                    .view
                    .turns
                    .get(*turn)?
                    .tool_call(*call)?
                    .approval
                    .as_ref()?;
                self.ahead
                    .answered(approval.id, *seq)
                    .then_some((*seq, *turn, *call))
            })
            .collect();
        for (seq, turn, call) in answered {
            self.view.pending_approval_index.remove(&seq);
            let Some(turn) = self.view.turns.get_mut(turn).map(Arc::make_mut) else {
                continue;
            };
            let parent = turn.tool_call_mut(call).and_then(|call| {
                call.approval.as_mut()?.answered_ahead = true;
                call.origin.parent()
            });
            if let Some(parent) = parent.and_then(|parent| turn.tool_call_mut(parent)) {
                parent.child_summary.pending = parent.child_summary.pending.saturating_sub(1);
            }
        }
    }
}
