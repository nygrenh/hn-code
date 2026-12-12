//! In-memory outbox: every mutation keeps one idempotency key across all sends.
//!
//! A change carrying a secret never enters it (S4 P5 NT).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::time::{Duration, Instant};

use id_base::{IdempotencyKey, SessionId};
use protocol::{Corr, MAX_PREVIEW};
use time_base::Timestamp;

use crate::view::{
    IntentId, Mutation, OutboxPersistence, OutboxRow, OutboxState, RpcFailure, SendPreview, Target,
};

use crate::wire::intent_out::utf8_prefix;

pub(crate) use persist::{decode_payload, encode_payload};
pub(crate) use upload::{MESSAGE_MEDIA_TYPE, Upload, UploadFault, needs_upload};

mod persist;
mod upload;

/// Keys of finished entries remembered, so a stale claim does not resurrect them.
const MAX_FINISHED: usize = 1024;

/// What the device store must learn about the outbox.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Journal {
    /// The entry was added or changed.
    Put(IntentId),
    /// A stored entry ended.
    Removed(IdempotencyKey),
}

/// The stored form of an entry: when it was queued and its encoded change.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Stored {
    pub(crate) created_at: Timestamp,
    pub(crate) payload: Vec<u8>,
}

/// Ordering scope: a session's changes keep intent order; master-scope ones too.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Scope {
    Master,
    Session(SessionId),
}

#[derive(Debug)]
pub(crate) struct OutboxEntry {
    pub(crate) intent: IntentId,
    pub(crate) key: IdempotencyKey,
    pub(crate) mutation: Mutation,
    /// The long message's upload, once one was needed.
    pub(crate) upload: Option<Upload>,
    state: OutboxState,
    conflict: Option<RpcFailure>,
    rebases: u32,
    corr: Option<Corr>,
    retry_at: Option<Instant>,
    attempts: u32,
    restored: bool,
    queued_at: Instant,
    /// `None` keeps the entry in memory only.
    pub(crate) stored: Option<Stored>,
}

impl OutboxEntry {
    fn new(
        intent: IntentId,
        key: IdempotencyKey,
        mutation: Mutation,
        queued_at: Instant,
        stored: Option<Stored>,
    ) -> Self {
        Self {
            intent,
            key,
            mutation,
            upload: None,
            state: OutboxState::Pending,
            conflict: None,
            rebases: 0,
            corr: None,
            retry_at: None,
            attempts: 0,
            restored: false,
            queued_at,
            stored,
        }
    }

    fn send_preview(&self) -> Option<SendPreview> {
        let Mutation::SendTurn { markdown, .. } = &self.mutation else {
            return None;
        };
        let unsent = !self.restored && self.attempts == 0 && self.state == OutboxState::Pending;
        Some(if unsent {
            SendPreview::Unsent(utf8_prefix(markdown, MAX_PREVIEW))
        } else {
            SendPreview::StatusOnly
        })
    }

    fn scope(&self) -> Scope {
        self.mutation
            .session()
            .map_or(Scope::Master, Scope::Session)
    }

    fn due(&self, now: Instant) -> bool {
        self.retry_at.is_none_or(|at| at <= now)
    }

    pub(crate) const fn state(&self) -> OutboxState {
        self.state
    }

    pub(crate) const fn rebases(&self) -> u32 {
        self.rebases
    }

    pub(crate) const fn conflict(&self) -> Option<&RpcFailure> {
        self.conflict.as_ref()
    }

    pub(crate) const fn attempts(&self) -> u32 {
        self.attempts
    }

    pub(crate) const fn persistence(&self) -> OutboxPersistence {
        if self.stored.is_some() {
            OutboxPersistence::Stored
        } else {
            OutboxPersistence::MemoryOnly
        }
    }
}

/// Bounded FIFO of unconfirmed changes; confirmed entries leave it.
#[derive(Debug)]
pub(crate) struct Outbox {
    entries: VecDeque<OutboxEntry>,
    capacity: usize,
    journal: Vec<Journal>,
    finished: VecDeque<IdempotencyKey>,
    finished_set: HashSet<IdempotencyKey>,
}

impl Outbox {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            capacity,
            journal: Vec::new(),
            finished: VecDeque::new(),
            finished_set: HashSet::new(),
        }
    }

    /// Store changes since the last call, in order.
    pub(crate) fn take_journal(&mut self) -> Vec<Journal> {
        std::mem::take(&mut self.journal)
    }

    pub(crate) fn holds_key(&self, key: IdempotencyKey) -> bool {
        self.entries.iter().any(|entry| entry.key == key)
    }

    /// Whether an entry with `key` ended in this run.
    pub(crate) fn finished_key(&self, key: IdempotencyKey) -> bool {
        self.finished_set.contains(&key)
    }

    fn ended(&mut self, entry: &OutboxEntry) {
        if entry.stored.is_some() {
            self.journal.push(Journal::Removed(entry.key));
        }
        if self.finished_set.insert(entry.key) {
            self.finished.push_back(entry.key);
        }
        while self.finished.len() > MAX_FINISHED {
            if let Some(oldest) = self.finished.pop_front() {
                self.finished_set.remove(&oldest);
            }
        }
    }

    fn changed(&mut self, intent: IntentId) {
        if self.get(intent).is_some_and(|entry| entry.stored.is_some()) {
            self.journal.push(Journal::Put(intent));
        }
    }

    pub(crate) fn is_full(&self) -> bool {
        self.entries.len() >= self.capacity
    }

    pub(crate) fn push(
        &mut self,
        intent: IntentId,
        key: IdempotencyKey,
        mutation: Mutation,
        queued_at: Instant,
        stored: Option<Stored>,
    ) {
        let entry = OutboxEntry::new(intent, key, mutation, queued_at, stored);
        self.entries.push_back(entry);
        self.changed(intent);
    }

    /// Adds an entry in `state` after `attempts` sends, as a claimed one resumes.
    pub(crate) fn restore(
        &mut self,
        intent: IntentId,
        key: IdempotencyKey,
        mutation: Mutation,
        queued_at: Instant,
        stored: Option<Stored>,
        (state, attempts): (OutboxState, u32),
    ) {
        let mut entry = OutboxEntry::new(intent, key, mutation, queued_at, stored);
        entry.state = state;
        entry.attempts = attempts;
        entry.restored = true;
        self.entries.push_back(entry);
        self.changed(intent);
    }

    /// Intents to send now: `Uncertain` first, then `Pending`, in intent order.
    /// An unsent entry holds back later entries of its scope; a conflicted one
    /// holds back nothing, since the master recorded nothing for it.
    pub(crate) fn sendable(&self, now: Instant) -> Vec<IntentId> {
        let mut held = BTreeSet::new();
        let mut uncertain = Vec::new();
        let mut pending = Vec::new();
        for entry in &self.entries {
            if matches!(entry.state, OutboxState::Sent | OutboxState::Conflict) {
                continue;
            }
            let scope = entry.scope();
            if !held.contains(&scope) && entry.due(now) {
                match entry.state {
                    OutboxState::Uncertain => uncertain.push(entry.intent),
                    OutboxState::Pending => pending.push(entry.intent),
                    OutboxState::Sent | OutboxState::Conflict => {}
                }
            }
            held.insert(scope);
        }
        uncertain.extend(pending);
        uncertain
    }

    pub(crate) fn get(&self, intent: IntentId) -> Option<&OutboxEntry> {
        self.entries.iter().find(|entry| entry.intent == intent)
    }

    pub(crate) fn get_mut(&mut self, intent: IntentId) -> Option<&mut OutboxEntry> {
        self.entries.iter_mut().find(|entry| entry.intent == intent)
    }

    /// A session's entries in intent order.
    pub(crate) fn of_session(&self, session: SessionId) -> impl Iterator<Item = &OutboxEntry> {
        self.entries
            .iter()
            .filter(move |entry| entry.mutation.session() == Some(session))
    }

    pub(crate) fn mark_sent(&mut self, intent: IntentId, corr: Corr) {
        if let Some(entry) = self.get_mut(intent) {
            entry.state = OutboxState::Sent;
            entry.corr = Some(corr);
            entry.retry_at = None;
            entry.attempts = entry.attempts.saturating_add(1);
        }
        self.changed(intent);
    }

    /// Outcome unknown: resend after `retry_at`, or at the next `Ready` without one.
    pub(crate) fn mark_uncertain(&mut self, intent: IntentId, retry_at: Option<Instant>) {
        if let Some(entry) = self.get_mut(intent) {
            entry.state = OutboxState::Uncertain;
            entry.corr = None;
            entry.retry_at = retry_at;
        }
    }

    /// The master refused for now and recorded nothing: send again later.
    pub(crate) fn mark_retry(&mut self, intent: IntentId, retry_at: Instant) {
        if let Some(entry) = self.get_mut(intent) {
            entry.state = OutboxState::Pending;
            entry.corr = None;
            entry.retry_at = Some(retry_at);
        }
    }

    /// An upload step was answered: the entry's next request is due now.
    pub(crate) fn mark_step_done(&mut self, intent: IntentId) {
        if let Some(entry) = self.get_mut(intent) {
            entry.state = OutboxState::Pending;
            entry.corr = None;
            entry.retry_at = None;
        }
    }

    /// A revision precondition failed: hold the entry for rebase or discard.
    pub(crate) fn mark_conflict(&mut self, intent: IntentId, failure: RpcFailure) {
        if let Some(entry) = self.get_mut(intent) {
            entry.state = OutboxState::Conflict;
            entry.conflict = Some(failure);
            entry.corr = None;
            entry.retry_at = None;
        }
    }

    /// Re-issues a conflicted entry against `revision` under a new key.
    /// The stored form follows: the old key ends, the new one is stored when
    /// `payload` is given.
    pub(crate) fn rebase(
        &mut self,
        intent: IntentId,
        key: IdempotencyKey,
        revision: u32,
        payload: impl FnOnce(&Mutation, IdempotencyKey) -> Option<Vec<u8>>,
    ) -> bool {
        let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.intent == intent && entry.state == OutboxState::Conflict)
        else {
            return false;
        };
        let Some(entry) = self.entries.get_mut(index) else {
            return false;
        };
        let old_key = entry.key;
        let was_stored = entry.stored.is_some();
        entry.mutation.rebase(revision);
        entry.key = key;
        entry.state = OutboxState::Pending;
        entry.conflict = None;
        entry.rebases = entry.rebases.saturating_add(1);
        entry.stored = entry.stored.take().and_then(|stored| {
            payload(&entry.mutation, key).map(|payload| Stored {
                created_at: stored.created_at,
                payload,
            })
        });
        if was_stored {
            self.journal.push(Journal::Removed(old_key));
        }
        self.changed(intent);
        true
    }

    /// Every entry in intent order.
    pub(crate) fn entries(&self) -> impl Iterator<Item = &OutboxEntry> {
        self.entries.iter()
    }

    pub(crate) fn remove(&mut self, intent: IntentId) -> Option<OutboxEntry> {
        let index = self
            .entries
            .iter()
            .position(|entry| entry.intent == intent)?;
        let entry = self.entries.remove(index)?;
        self.ended(&entry);
        Some(entry)
    }

    /// The connection ended: everything sent is now of unknown outcome, and an
    /// upload resumes by asking the master where it stands.
    pub(crate) fn connection_lost(&mut self) -> Vec<IntentId> {
        let mut lost = Vec::new();
        for entry in &mut self.entries {
            if let Some(upload) = &mut entry.upload {
                upload.resume();
            }
            if entry.state == OutboxState::Sent {
                entry.state = OutboxState::Uncertain;
                entry.corr = None;
                entry.retry_at = None;
                lost.push(entry.intent);
            }
        }
        lost
    }

    /// Delay before retry `attempts` of `intent`: doubling from 1 s, capped at `max`.
    pub(crate) fn retry_delay(&self, intent: IntentId, max: Duration) -> Duration {
        let attempts = self.get(intent).map_or(0, |entry| entry.attempts);
        let shift = attempts.saturating_sub(1).min(16);
        Duration::from_secs(1_u64 << shift).min(max)
    }

    /// Removes and returns entries older than `max_age`.
    pub(crate) fn take_expired(&mut self, now: Instant, max_age: Duration) -> Vec<IntentId> {
        let expired: Vec<IntentId> = self
            .entries
            .iter()
            .filter(|entry| now.saturating_duration_since(entry.queued_at) >= max_age)
            .map(|entry| entry.intent)
            .collect();
        for intent in &expired {
            self.remove(*intent);
        }
        expired
    }

    /// Removes every entry, for a master that can no longer be used.
    pub(crate) fn drain(&mut self) -> Vec<IntentId> {
        let entries: Vec<OutboxEntry> = self.entries.drain(..).collect();
        for entry in &entries {
            self.ended(entry);
        }
        entries.into_iter().map(|entry| entry.intent).collect()
    }

    /// The next future retry; one already due waits for room, not for time.
    pub(crate) fn next_retry(&self, now: Instant) -> Option<Instant> {
        self.entries
            .iter()
            .filter_map(|entry| entry.retry_at)
            .filter(|at| *at > now)
            .min()
    }

    /// Provisional rows, oldest first.
    pub(crate) fn rows(&self) -> Vec<OutboxRow> {
        self.entries
            .iter()
            .map(|entry| OutboxRow {
                intent: entry.intent,
                idempotency_key: entry.key,
                session: entry.mutation.session(),
                item_kind: entry.mutation.item_kind(),
                state: entry.state,
                attempts: entry.attempts,
                kind: entry.mutation.kind(),
                target: Target::of(&entry.mutation),
                send_preview: entry.send_preview(),
                item: entry.mutation.target_item(),
                upload: entry.upload.as_ref().map(Upload::progress),
                conflict: entry.conflict.clone(),
                persistence: entry.persistence(),
            })
            .collect()
    }
}
