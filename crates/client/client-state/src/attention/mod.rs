//! Per-master attention feed projection and notification dedup (S3-2 §3.8, R-08).
//!
//! The feed is state-based: one entry per session. Notifications fire on
//! transitions; a bounded set of already-notified items keeps a replayed or
//! re-snapshotted transition from firing twice in one client run.
use crate::prelude::*;

use std::collections::{BTreeMap, HashSet, VecDeque};

use id_base::{ApprovalId, ItemId, MasterId, PlanId, SessionId, SummaryChoiceId, TurnId};
use protocol::{AttentionChanges, AttentionSnapshotPage, Page};

use crate::view::{AttentionEntry, AttentionState, AttentionView, Notification, NotifyKind};
use crate::wire::attention::attention_entry;

/// Largest number of entries a buffered snapshot may hold.
const MAX_SNAPSHOT_ENTRIES: usize = 262_144;
/// Items remembered as notified; the oldest are forgotten first.
const MAX_NOTIFIED: usize = 4_096;

/// Identity of one notifiable item; ids are unique per master.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum NotifyKey {
    Approval(ApprovalId),
    /// A later turn that leaves the plan waiting is news again.
    Plan(PlanId, Option<TurnId>),
    Choice(SummaryChoiceId),
    TurnFinished(TurnId),
    TurnFailed(TurnId),
    Interrupted(ItemId),
}

fn notification(entry: &AttentionEntry) -> Option<(NotifyKey, NotifyKind)> {
    Some(match &entry.state {
        AttentionState::AwaitingApproval {
            approval,
            tool,
            count,
            ..
        } => (
            NotifyKey::Approval(*approval),
            NotifyKind::AwaitingApproval {
                approval: *approval,
                count: *count,
                tool: tool.clone(),
            },
        ),
        AttentionState::PlanReady { plan, turn, title } => (
            NotifyKey::Plan(*plan, *turn),
            NotifyKind::PlanReady {
                plan: *plan,
                title: title.clone(),
            },
        ),
        AttentionState::AwaitingChoice {
            choice,
            old_model,
            new_model,
        } => (
            NotifyKey::Choice(*choice),
            NotifyKind::AwaitingChoice {
                choice: *choice,
                old_model: old_model.clone(),
                new_model: new_model.clone(),
            },
        ),
        AttentionState::TurnFinished { turn } => (
            NotifyKey::TurnFinished(*turn),
            NotifyKind::TurnFinished { turn: *turn },
        ),
        AttentionState::TurnFailed { turn, class } => (
            NotifyKey::TurnFailed(*turn),
            NotifyKind::TurnFailed {
                turn: *turn,
                class: *class,
            },
        ),
        AttentionState::Interrupted { item, effects } => (
            NotifyKey::Interrupted(*item),
            NotifyKind::Interrupted {
                item: *item,
                effects: *effects,
            },
        ),
        AttentionState::None | AttentionState::Unknown(_) => return None,
    })
}

/// How many approvals `entry` says wait.
const fn waiting(entry: &AttentionEntry) -> u32 {
    match entry.state {
        AttentionState::AwaitingApproval { count, .. } => count,
        _ => 0,
    }
}

/// Bounded FIFO set of notified items.
#[derive(Debug, Default)]
struct Notified {
    keys: HashSet<NotifyKey>,
    order: VecDeque<NotifyKey>,
}

impl Notified {
    /// Records `key`; `false` when it was already notified.
    fn insert(&mut self, key: NotifyKey) -> bool {
        if !self.keys.insert(key) {
            return false;
        }
        self.order.push_back(key);
        while self.order.len() > MAX_NOTIFIED {
            if let Some(oldest) = self.order.pop_front() {
                self.keys.remove(&oldest);
            }
        }
        true
    }
}

/// One master's attention feed.
#[derive(Debug, Default)]
pub(crate) struct AttentionProjection {
    cursor: Option<u64>,
    entries: BTreeMap<SessionId, AttentionEntry>,
    pending: Option<Vec<AttentionEntry>>,
    loaded: bool,
    snapshots_seen: u32,
    notified: Notified,
}

impl AttentionProjection {
    /// The cursor to resume from; `None` asks for a snapshot.
    pub(crate) const fn cursor(&self) -> Option<u64> {
        self.cursor
    }

    /// A new subscription starts; a half-received snapshot is void.
    pub(crate) fn subscription_started(&mut self) {
        self.pending = None;
    }

    /// The master asked for a resync: the next subscription takes a snapshot.
    /// Notified items stay remembered.
    pub(crate) fn reset(&mut self) {
        self.cursor = None;
        self.pending = None;
    }

    /// Replay caught up.
    pub(crate) fn live(&mut self) {
        self.loaded = true;
    }

    /// Notifies `entry` unless it was notified before.
    fn notify(&mut self, entry: &AttentionEntry, out: &mut Vec<Notification>) {
        // One notification per episode: from no waiting approval to the first.
        if let AttentionState::AwaitingApproval { count, .. } = entry.state {
            let before = self.entries.get(entry.session.id()).map_or(0, waiting);
            if count == 0 || before > 0 {
                return;
            }
        }
        if let Some((key, kind)) = notification(entry)
            && self.notified.insert(key)
        {
            out.push(Notification {
                session: entry.session,
                project: entry.project,
                kind,
            });
        }
    }

    /// Buffers one page and swaps the feed in at the last page. The first
    /// snapshot of a run announces only what waits for an answer; older outcomes
    /// are state, not news. Later snapshots announce whatever was not notified.
    pub(crate) fn apply_snapshot(
        &mut self,
        master: MasterId,
        page: AttentionSnapshotPage,
    ) -> Result<Option<Vec<Notification>>, Error> {
        let mut buffer = self.pending.take().unwrap_or_default();
        for entry in page.entries {
            buffer.push(attention_entry(master, entry)?);
        }
        if buffer.len() > MAX_SNAPSHOT_ENTRIES {
            return Err(client_state_err!(
                Invalid { field: "snapshot" },
                "attention snapshot is too large"
            ));
        }
        if page.page == Page::More {
            self.pending = Some(buffer);
            return Ok(None);
        }
        let first = self.snapshots_seen == 0;
        self.snapshots_seen = self.snapshots_seen.saturating_add(1);
        let mut notifications = Vec::new();
        let mut next = BTreeMap::new();
        for entry in buffer {
            let news = !first
                || matches!(
                    entry.state,
                    AttentionState::AwaitingApproval { .. }
                        | AttentionState::AwaitingChoice { .. }
                        | AttentionState::PlanReady { .. }
                );
            if news {
                self.notify(&entry, &mut notifications);
            } else if let Some((key, _)) = notification(&entry) {
                self.notified.insert(key);
            }
            if entry.state != AttentionState::None {
                next.insert(*entry.session.id(), entry);
            }
        }
        self.entries = next;
        self.cursor = Some(page.cursor.seq);
        self.loaded = true;
        Ok(Some(notifications))
    }

    /// Applies transitions past the cursor, in order. Stops at the first bad
    /// entry with the cursor on the last good one.
    pub(crate) fn apply_changes(
        &mut self,
        master: MasterId,
        changes: AttentionChanges,
        applied: &mut Vec<AttentionEntry>,
        notifications: &mut Vec<Notification>,
    ) -> Result<(), Error> {
        for entry in changes.entries {
            if self.cursor.is_some_and(|cursor| entry.seq <= cursor) {
                continue;
            }
            let entry = attention_entry(master, entry)?;
            self.notify(&entry, notifications);
            self.cursor = Some(entry.seq);
            if entry.state == AttentionState::None {
                self.entries.remove(entry.session.id());
            } else {
                self.entries.insert(*entry.session.id(), entry.clone());
            }
            applied.push(entry);
        }
        Ok(())
    }

    pub(crate) fn entry(&self, session: SessionId) -> Option<&AttentionEntry> {
        self.entries.get(&session)
    }

    pub(crate) fn view(&self, followed: bool) -> AttentionView {
        let mut entries: Vec<AttentionEntry> = self.entries.values().cloned().collect();
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.seq));
        AttentionView {
            entries,
            loaded: self.loaded,
            followed,
        }
    }
}
