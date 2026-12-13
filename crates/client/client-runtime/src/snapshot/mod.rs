//! Immutable views the state owner publishes after every change.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use client_state::view::{
    ActionOutcome, AttentionView, ConnectionView, FailedDraft, IntentId, IntentReply,
    MasterListPart, MergedMasters, OutboxPersistence, OutboxRow, PendingView, Q, QueueView,
    ReadRequest, Remote, RequestViews, SessionListView, SessionView, Target,
};
use client_state::{ClientState, RegistryRecord};
use id_base::{MasterId, SessionId};

/// Runtime knowledge about whether an unconfirmed outbox row can be recovered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutboxWriteState {
    /// At least one real first insert for this row's current key succeeded.
    Durable,
    /// An eligible row is waiting for its first successful store receipt.
    AwaitingWrite,
    /// The row has no stored representation or durable outbox configuration.
    MemoryOnly,
    /// The configured outbox backend could not perform the write.
    Unavailable,
    /// Its first write was rejected or failed; no successful insert is known.
    Failed,
}

/// Counts of active outbox rows by runtime-observed persistence state.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct OutboxWriteCounts {
    /// Rows known to have a successful first insert for their current key.
    pub durable: usize,
    /// Eligible rows whose first insert has not completed successfully.
    pub awaiting_write: usize,
    /// Rows which are not eligible for durable storage.
    pub memory_only: usize,
    /// Eligible rows with no usable outbox backend.
    pub unavailable: usize,
    /// Rows whose first insert was rejected or failed.
    pub failed: usize,
}

impl OutboxWriteCounts {
    /// Rows not known to survive process exit before master confirmation.
    pub const fn unsafe_rows(self) -> usize {
        self.awaiting_write + self.memory_only + self.unavailable + self.failed
    }
}

/// One master's state at one point in time.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MasterSnapshot {
    connection: ConnectionView,
    session_list: Arc<SessionListView>,
    session_list_fetch: client_state::view::Fetch,
    attention: Arc<AttentionView>,
    outbox: Arc<[OutboxRow]>,
    record: Option<RegistryRecord>,
}

impl MasterSnapshot {
    /// The registry entry: label, endpoints, auto-connect, revoked or active,
    /// last Ready time. `None` only while a master is being removed.
    pub fn record(&self) -> Option<&RegistryRecord> {
        self.record.as_ref()
    }

    /// The attention feed: pending approvals and finished, failed or
    /// interrupted work across the master's sessions.
    pub fn attention(&self) -> &Arc<AttentionView> {
        &self.attention
    }

    /// Connection phase, device and capabilities.
    pub fn connection(&self) -> &ConnectionView {
        &self.connection
    }

    /// Projects and session rows.
    pub fn session_list(&self) -> &Arc<SessionListView> {
        &self.session_list
    }

    /// Projects and sessions with their fetch state.
    pub fn session_list_remote(&self) -> Remote<Arc<SessionListView>> {
        use client_state::view::{MasterPhase, RemoteSource, ViewSource};
        let source = if self.session_list.source == ViewSource::Cache
            || self.connection.phase != MasterPhase::Ready
        {
            RemoteSource::Cache
        } else {
            RemoteSource::Live
        };
        Remote {
            value: self
                .session_list
                .loaded
                .then(|| Arc::clone(&self.session_list)),
            fetch: self.session_list_fetch.clone(),
            source,
        }
    }

    /// Unconfirmed changes, oldest first.
    pub fn outbox(&self) -> &[OutboxRow] {
        &self.outbox
    }
}

/// Everything UIs read, at one point in time. Cheap to clone and share.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClientSnapshot {
    version: u64,
    masters: BTreeMap<MasterId, MasterSnapshot>,
    sessions: BTreeMap<Q<SessionId>, Arc<SessionView>>,
    queues: BTreeMap<Q<SessionId>, Remote<Arc<QueueView>>>,
    requests: Arc<RequestViews>,
    outbox_writes: BTreeMap<IntentId, OutboxWriteState>,
}

impl ClientSnapshot {
    /// Builds a snapshot of `state` with the opened `sessions` and followed `queues`.
    pub(crate) fn capture(
        version: u64,
        state: &ClientState,
        (sessions, queues): (&BTreeSet<Q<SessionId>>, &BTreeSet<Q<SessionId>>),
        records: &BTreeMap<MasterId, RegistryRecord>,
        mut outboxes: BTreeMap<MasterId, Vec<OutboxRow>>,
        outbox_writes: BTreeMap<IntentId, OutboxWriteState>,
    ) -> Self {
        let masters = state
            .masters()
            .filter_map(|master| {
                let connection = state.connection(master)?;
                let session_list = state.session_list(master)?;
                let attention = state.attention(master)?;
                let session_list_fetch = state.session_list_fetch(master)?;
                Some((
                    master,
                    MasterSnapshot {
                        connection,
                        session_list: Arc::new(session_list),
                        session_list_fetch,
                        attention: Arc::new(attention),
                        outbox: outboxes.remove(&master).unwrap_or_default().into(),
                        record: records.get(&master).cloned(),
                    },
                ))
            })
            .collect();
        let sessions = sessions
            .iter()
            .filter_map(|session| {
                state
                    .session(*session)
                    .map(|view| (*session, Arc::new(view)))
            })
            .collect();
        let queues = queues
            .iter()
            .map(|session| (*session, state.queue_remote(*session).map(Arc::new)))
            .collect();
        Self {
            version,
            masters,
            sessions,
            queues,
            requests: Arc::clone(state.requests()),
            outbox_writes,
        }
    }

    /// Increases with every published snapshot.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The registered masters.
    pub fn masters(&self) -> impl Iterator<Item = MasterId> + '_ {
        self.masters.keys().copied()
    }

    /// One master's state.
    pub fn master(&self, master: MasterId) -> Option<&MasterSnapshot> {
        self.masters.get(&master)
    }

    /// One master's connection state.
    pub fn connection(&self, master: MasterId) -> Option<&ConnectionView> {
        self.masters.get(&master).map(MasterSnapshot::connection)
    }

    /// An opened session's transcript.
    pub fn session(&self, session: Q<SessionId>) -> Option<&Arc<SessionView>> {
        self.sessions.get(&session)
    }

    /// A followed queue, with this client's unconfirmed changes laid over it.
    /// Follow one with [`client_state::view::Intent::OpenQueue`].
    pub fn queue(&self, session: Q<SessionId>) -> Option<&Arc<QueueView>> {
        self.queues.get(&session)?.value.as_ref()
    }

    /// A followed queue's projection and fetch state. Rows can remain visible offline.
    pub fn queue_remote(&self, session: Q<SessionId>) -> Remote<Arc<QueueView>> {
        self.queues.get(&session).cloned().unwrap_or_default()
    }

    /// Projects, sessions, connections and full attention feeds across all masters.
    pub fn merged_masters(&self) -> MergedMasters {
        MergedMasters::merge(self.masters.values().map(|master| MasterListPart {
            label: master.record.as_ref().map(|record| record.label.clone()),
            connection: master.connection.clone(),
            list: Arc::clone(&master.session_list),
            attention: Arc::clone(&master.attention),
        }))
    }

    /// The latest fetch state and available value for a read query.
    pub fn remote(&self, query: &ReadRequest) -> Remote<Arc<IntentReply>> {
        self.requests.remote(query)
    }

    /// Newest pending action for a target, if tracked.
    pub fn pending_for(&self, target: Target) -> Option<&PendingView> {
        self.requests.pending_for(target)
    }

    /// Newest terminal action result for a target, if tracked.
    pub fn outcome_for(&self, target: Target) -> Option<&ActionOutcome> {
        self.requests.outcome_for(target)
    }

    /// Unconfirmed text to recover in this session, by submission order.
    pub fn failed_drafts(&self, session: Q<SessionId>) -> impl Iterator<Item = &FailedDraft> {
        self.requests.failed_drafts(session)
    }

    /// All unconfirmed submitted text, paired with its master-qualified session
    /// key. Ordering is by session key and then intent id.
    pub fn all_failed_drafts(&self) -> impl Iterator<Item = (Q<SessionId>, &FailedDraft)> {
        self.requests.all_failed_drafts()
    }

    /// Runtime-observed persistence state for one active outbox row.
    pub fn outbox_write_state(&self, intent: IntentId) -> Option<OutboxWriteState> {
        self.outbox_writes.get(&intent).copied()
    }

    /// Counts every active outbox row by its runtime-observed persistence state.
    pub fn outbox_write_counts(&self) -> OutboxWriteCounts {
        let mut counts = OutboxWriteCounts::default();
        for state in self.outbox_writes.values() {
            match state {
                OutboxWriteState::Durable => counts.durable += 1,
                OutboxWriteState::AwaitingWrite => counts.awaiting_write += 1,
                OutboxWriteState::MemoryOnly => counts.memory_only += 1,
                OutboxWriteState::Unavailable => counts.unavailable += 1,
                OutboxWriteState::Failed => counts.failed += 1,
            }
        }
        counts
    }
}
