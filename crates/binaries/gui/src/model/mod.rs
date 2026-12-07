//! What the shell shows: client-state snapshots of every master, merged.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use client_state::re_exports::{MasterId, ProjectId, SessionId};
use client_state::view::{
    AttentionEntry, AttentionView, ConnectionView, IntentId, MasterPhase, ProjectView, Q,
    QueueView, SessionListView, SessionRow, SessionView, ViewSource,
};

/// One master's connection, for the per-master indicator.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct MasterRow {
    /// The master.
    pub(crate) id: MasterId,
    /// Registry label, or the master's own name when it has none.
    pub(crate) label: String,
    /// Connection phase.
    pub(crate) phase: MasterPhase,
    /// Whether its session list is the offline cache's, not the master's feed.
    pub(crate) cached: bool,
    /// Largest blob chunk the connection negotiated; `None` until then.
    pub(crate) max_blob_chunk: Option<u32>,
}

impl MasterRow {
    /// What the indicator says: the phase, or that cached rows are shown.
    pub(crate) const fn status(&self) -> &'static str {
        if self.cached && !matches!(self.phase, MasterPhase::Ready) {
            "offline · cached"
        } else {
            phase_text(self.phase)
        }
    }
}

/// One master's part of a snapshot.
#[derive(Clone, Debug)]
pub(crate) struct MasterPart {
    /// The registry label, when the master is in the registry.
    pub(crate) label: Option<String>,
    /// Connection state.
    pub(crate) connection: ConnectionView,
    /// Projects and sessions.
    pub(crate) list: Arc<SessionListView>,
    /// Attention feed.
    pub(crate) attention: Arc<AttentionView>,
}

/// Snapshots of every master; replaced whole as the runtime publishes.
#[derive(Clone, Debug, Default)]
pub(crate) struct Model {
    /// Projects and sessions of every master; sessions newest activity first.
    pub(crate) list: SessionListView,
    /// Opened transcripts.
    pub(crate) transcripts: HashMap<Q<SessionId>, Arc<SessionView>>,
    /// Followed queues.
    pub(crate) queues: HashMap<Q<SessionId>, Arc<QueueView>>,
    /// Registered masters, by label.
    pub(crate) masters: Vec<MasterRow>,
    /// Approvals waiting on any master, oldest first.
    pub(crate) awaiting: Vec<AttentionEntry>,
    /// Unconfirmed changes held only in memory: lost if hn-code exits first.
    pub(crate) unsaved: HashSet<IntentId>,
}

impl Model {
    /// Merges masters' parts; `transcript` looks up opened sessions by row.
    pub(crate) fn merge(
        parts: Vec<MasterPart>,
        transcript: impl Fn(Q<SessionId>) -> Option<Arc<SessionView>>,
    ) -> Self {
        let mut model = Self {
            list: SessionListView {
                loaded: true,
                ..SessionListView::default()
            },
            ..Self::default()
        };
        for part in parts {
            let connection = part.connection;
            let label = [part.label, Some(connection.label.clone())]
                .into_iter()
                .flatten()
                .find(|label| !label.is_empty())
                .or_else(|| connection.master_name.clone())
                .unwrap_or_default();
            model.masters.push(MasterRow {
                id: connection.master,
                label,
                phase: connection.phase,
                cached: part.list.source == ViewSource::Cache,
                max_blob_chunk: connection.max_blob_chunk,
            });
            model.list.loaded &= part.list.loaded;
            model
                .list
                .projects
                .extend(part.list.projects.iter().cloned());
            model
                .list
                .sessions
                .extend(part.list.sessions.iter().cloned());
            model
                .awaiting
                .extend(part.attention.awaiting_approval().cloned());
        }
        model.masters.sort_by(|a, b| a.label.cmp(&b.label));
        model.list.projects.sort_by(|a, b| a.name.cmp(&b.name));
        model
            .list
            .sessions
            .sort_by_key(|row| std::cmp::Reverse(row.last_activity));
        model.awaiting.sort_by_key(|entry| entry.at);
        model.transcripts = model
            .list
            .sessions
            .iter()
            .filter_map(|row| transcript(row.id).map(|view| (row.id, view)))
            .collect();
        model
    }

    /// The list row of `id`.
    pub(crate) fn row(&self, id: Q<SessionId>) -> Option<&SessionRow> {
        self.list.sessions.iter().find(|s| s.id == id)
    }

    /// The project of a row.
    pub(crate) fn project_of(&self, row: &SessionRow) -> Option<&ProjectView> {
        self.list
            .projects
            .iter()
            .find(|p| p.id.master() == row.id.master() && *p.id.id() == row.project)
    }

    /// The sessions of `project`, newest activity first.
    pub(crate) fn sessions_in(&self, project: Q<ProjectId>) -> impl Iterator<Item = &SessionRow> {
        self.list
            .sessions_in(*project.id())
            .filter(move |s| s.id.master() == project.master())
    }

    /// The opened transcript of `id`.
    pub(crate) fn transcript(&self, id: Q<SessionId>) -> Option<&SessionView> {
        self.transcripts.get(&id).map(Arc::as_ref)
    }

    /// The session with the newest activity.
    pub(crate) fn newest(&self) -> Option<Q<SessionId>> {
        self.list.sessions.first().map(|s| s.id)
    }

    /// The connection of `master`.
    pub(crate) fn master(&self, master: MasterId) -> Option<&MasterRow> {
        self.masters.iter().find(|m| m.id == master)
    }
}

/// A short human name of a connection phase.
pub(crate) const fn phase_text(phase: MasterPhase) -> &'static str {
    match phase {
        MasterPhase::Disconnected => "disconnected",
        MasterPhase::Connecting | MasterPhase::Handshaking | MasterPhase::Negotiating => {
            "connecting"
        }
        MasterPhase::PairingRequired => "needs pairing",
        MasterPhase::Pairing => "pairing",
        MasterPhase::Ready => "connected",
        MasterPhase::Backoff { .. } => "reconnecting",
        MasterPhase::Revoked => "device revoked",
        MasterPhase::VersionMismatch { .. } => "incompatible version",
        MasterPhase::WrongMaster => "wrong master key",
        _ => "unknown",
    }
}
