//! Immutable views the state owner publishes after every change.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use client_state::view::{
    AttentionView, ConnectionView, OutboxRow, Q, QueueView, SessionListView, SessionView,
};
use client_state::{ClientState, RegistryRecord};
use id_base::{MasterId, SessionId};

/// One master's state at one point in time.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MasterSnapshot {
    connection: ConnectionView,
    session_list: Arc<SessionListView>,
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
    queues: BTreeMap<Q<SessionId>, Arc<QueueView>>,
}

impl ClientSnapshot {
    /// Builds a snapshot of `state` with the opened `sessions` and followed `queues`.
    pub(crate) fn capture(
        version: u64,
        state: &ClientState,
        (sessions, queues): (&BTreeSet<Q<SessionId>>, &BTreeSet<Q<SessionId>>),
        records: &BTreeMap<MasterId, RegistryRecord>,
    ) -> Self {
        let masters = state
            .masters()
            .filter_map(|master| {
                let connection = state.connection(master)?;
                let session_list = state.session_list(master)?;
                let attention = state.attention(master)?;
                Some((
                    master,
                    MasterSnapshot {
                        connection,
                        session_list: Arc::new(session_list),
                        attention: Arc::new(attention),
                        outbox: state.outbox(master).into(),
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
            .filter_map(|session| state.queue(*session).map(|view| (*session, Arc::new(view))))
            .collect();
        Self {
            version,
            masters,
            sessions,
            queues,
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
        self.queues.get(&session)
    }
}
