//! What the shell shows: client-state snapshots of every master, merged.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use client_runtime::ClientSnapshot;
use client_state::re_exports::{MasterId, ProjectId, SessionId};
use client_state::view::{
    AttentionView, IntentId, MasterPhase, MergedMasters, ProjectView, Q, QueueView,
    SessionListView, SessionRow, SessionView,
};

#[cfg(test)]
pub(crate) use client_state::view::MasterListPart as MasterPart;
pub(crate) use client_state::view::MasterRow;

use crate::conversation::prepared::PreparedSession;

/// Snapshots of every master; replaced whole as the runtime publishes.
#[derive(Clone, Debug, Default)]
pub(crate) struct Model {
    /// Projects and sessions of every master; sessions newest activity first.
    pub(crate) list: SessionListView,
    pub(crate) project_labels: HashMap<Q<SessionId>, String>,
    pub(crate) session_labels: HashMap<Q<SessionId>, String>,
    /// Opened transcripts.
    pub(crate) transcripts: HashMap<Q<SessionId>, Arc<SessionView>>,
    /// The transcripts' texts parsed ahead; a view parses whatever is missing.
    pub(crate) prepared: HashMap<Q<SessionId>, Arc<PreparedSession>>,
    /// Followed queues.
    pub(crate) queues: HashMap<Q<SessionId>, Arc<QueueView>>,
    /// Registered masters, by label.
    pub(crate) masters: Vec<MasterRow>,
    /// Attention across masters, oldest first.
    pub(crate) attention: AttentionView,
    pub(crate) snapshot: Arc<ClientSnapshot>,
    #[cfg(test)]
    pub(crate) test_pending: HashMap<client_state::view::Target, client_state::view::PendingView>,
    #[cfg(test)]
    pub(crate) test_outcomes:
        HashMap<client_state::view::Target, client_state::view::ActionOutcome>,
    #[cfg(test)]
    pub(crate) test_drafts: HashMap<Q<SessionId>, Vec<client_state::view::FailedDraft>>,
    #[cfg(test)]
    pub(crate) reads: HashMap<
        client_state::view::ReadRequest,
        client_state::view::Remote<Arc<client_state::view::IntentReply>>,
    >,
    /// Unconfirmed changes held only in memory: lost if hn-code exits first.
    pub(crate) unsaved: HashSet<IntentId>,
}

impl Model {
    /// A device by name: this one, a listed one, else a plain "another device".
    pub(crate) fn device_label(
        &self,
        master: client_state::re_exports::MasterId,
        device: client_state::re_exports::DeviceId,
    ) -> String {
        let own = self.own_device(master);
        let listed = self.remote(&client_state::view::ReadRequest::ListDevices(master));
        let rows = match listed.value.as_deref() {
            Some(client_state::view::IntentReply::Devices(rows)) => rows.as_slice(),
            _ => &[],
        };
        device_name(own, rows, device)
    }

    /// This device under `master`.
    pub(crate) fn own_device(
        &self,
        master: client_state::re_exports::MasterId,
    ) -> Option<client_state::re_exports::DeviceId> {
        let master = self.snapshot.master(master)?;
        master.connection().device.as_ref().map(|device| device.id)
    }

    #[cfg(test)]
    pub(crate) fn merge(
        parts: Vec<MasterPart>,
        transcript: impl Fn(Q<SessionId>) -> Option<Arc<SessionView>>,
    ) -> Self {
        Self::from_merged(MergedMasters::merge(parts), transcript)
    }

    pub(crate) fn from_merged(
        MergedMasters {
            list,
            masters,
            attention,
        }: MergedMasters,
        transcript: impl Fn(Q<SessionId>) -> Option<Arc<SessionView>>,
    ) -> Self {
        let transcripts = list
            .sessions
            .iter()
            .filter_map(|row| transcript(row.id).map(|view| (row.id, view)))
            .collect();
        Self {
            list,
            masters,
            attention,
            transcripts,
            ..Self::default()
        }
    }

    pub(crate) fn remote(
        &self,
        query: &client_state::view::ReadRequest,
    ) -> client_state::view::Remote<Arc<client_state::view::IntentReply>> {
        #[cfg(test)]
        if let Some(remote) = self.reads.get(query) {
            return remote.clone();
        }
        self.snapshot.remote(query)
    }

    pub(crate) fn pending_for(
        &self,
        target: client_state::view::Target,
    ) -> Option<&client_state::view::PendingView> {
        #[cfg(test)]
        if let Some(pending) = self.test_pending.get(&target) {
            return Some(pending);
        }
        self.snapshot.pending_for(target)
    }

    pub(crate) fn outcome_for(
        &self,
        target: client_state::view::Target,
    ) -> Option<&client_state::view::ActionOutcome> {
        #[cfg(test)]
        if let Some(outcome) = self.test_outcomes.get(&target) {
            return Some(outcome);
        }
        self.snapshot.outcome_for(target)
    }

    pub(crate) fn failed_drafts(
        &self,
        session: Q<SessionId>,
    ) -> impl Iterator<Item = &client_state::view::FailedDraft> {
        let drafts = self.snapshot.failed_drafts(session);
        #[cfg(test)]
        let drafts = drafts.chain(self.test_drafts.get(&session).into_iter().flatten());
        drafts
    }

    #[cfg(test)]
    pub(crate) fn set_read(
        &mut self,
        resource: client_state::view::ReadRequest,
        result: Result<client_state::view::IntentReply, client_state::view::IntentFailure>,
    ) {
        use client_state::view::{Fetch, Remote};
        let remote = match result {
            Ok(reply) => Remote {
                value: Some(Arc::new(reply)),
                ..Remote::default()
            },
            Err(failure) => Remote {
                fetch: Fetch::Failed(failure),
                ..Remote::default()
            },
        };
        self.reads.insert(resource, remote);
    }

    pub(crate) fn label_sessions(&mut self, offset: client_present::re_exports::UtcOffset) {
        use client_present::{SessionLabelScope, session_labels};
        self.session_labels = session_labels(
            &self.list.sessions,
            &self.list.projects,
            SessionLabelScope::WithinProject,
            offset,
        );
        self.project_labels = session_labels(
            &self.list.sessions,
            &self.list.projects,
            SessionLabelScope::AcrossProjects,
            offset,
        );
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
pub(crate) fn phase_text(phase: MasterPhase) -> String {
    client_present::master_phase(phase, None).headline(client_present::Case::Lower)
}

pub(crate) fn master_status(master: &MasterRow) -> String {
    if master.cached && master.phase != MasterPhase::Ready {
        "offline, cached".into()
    } else {
        phase_text(master.phase)
    }
}

/// A device's name: "this device" for `own` or a row flagged so, the listed name, else "another device".
pub(crate) fn device_name(
    own: Option<client_state::re_exports::DeviceId>,
    rows: &[client_state::view::DeviceInfoView],
    device: client_state::re_exports::DeviceId,
) -> String {
    let row = rows.iter().find(|row| row.id == device);
    if own == Some(device) || row.is_some_and(|row| row.this_device) {
        return "this device".into();
    }
    row.filter(|row| !row.name.is_empty())
        .map_or_else(|| "another device".into(), |row| row.name.clone())
}
