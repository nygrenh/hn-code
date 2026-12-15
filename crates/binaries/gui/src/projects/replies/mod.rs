//! Outcomes of catalog intents, and per-snapshot upkeep: offers are asked of
//! each master once per connection.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::HashSet;

use client_state::re_exports::{MasterId, SessionId};
use client_state::view::{
    ClientEvent, Fetch, Intent, IntentFailure, IntentReply, IntentStatus, MasterPhase, Q,
    ReadRequest, Remote, RemoteSource,
};

use crate::app::App;

use client_state::view::{IntentId, Mutation, MutationKind, Target};

fn target_master(target: Target) -> MasterId {
    match target {
        Target::Session(id) => id.master(),
        Target::Queue(id) => id.master(),
        Target::Approval(id) => id.master(),
        Target::Profile(id) => id.master(),
        Target::Project(id) => id.master(),
        Target::Device(id) => id.master(),
        Target::Invite(id) => id.master(),
        Target::Projects(id) | Target::Profiles(id) | Target::Invites(id) => id,
    }
}

impl App {
    /// Routes terminal flow replies and notices by their affected target.
    pub(crate) fn catalog_event(&mut self, event: &ClientEvent) {
        if let ClientEvent::Intent {
            status: IntentStatus::Completed(_),
            action: Some(action),
            ..
        } = event
            && matches!(
                action.kind,
                MutationKind::SetPolicy | MutationKind::RespondApproval
            )
        {
            self.refresh_permissions();
        }
        if self.launch_event(event)
            || self.setup_probe_event(event)
            || self.defaults_event(event)
            || self.wizard_event(event)
        {
            return;
        }
        let ClientEvent::Intent { id, status, action } = event else {
            return;
        };
        if action.as_ref().is_some_and(|action| {
            matches!(
                action.kind,
                MutationKind::ArchiveProject | MutationKind::ArchiveSession
            )
        }) {
            match status {
                IntentStatus::Completed(reply) => self.archive_finished(*id, Some(reply)),
                IntentStatus::Failed(_) | IntentStatus::Conflict(_) => {
                    self.archive_finished(*id, None)
                }
                IntentStatus::Queued | IntentStatus::Uncertain => {}
            }
        }
        let result = match status {
            IntentStatus::Completed(reply) => Ok(reply),
            IntentStatus::Failed(failure) => Err(failure.clone()),
            IntentStatus::Conflict(problem) => Err(IntentFailure::Conflict(problem.clone())),
            IntentStatus::Queued | IntentStatus::Uncertain => return,
        };
        if self.catalog_flow_reply(*id, &result) {
            return;
        }
        if let Some(action) = action {
            match (action.target, action.kind, result) {
                (Target::Session(session), MutationKind::DeleteSession, Ok(_)) => {
                    self.forget_session(session)
                }
                (
                    Target::Project(_),
                    MutationKind::UnarchiveProject,
                    Ok(IntentReply::Project(project, _)),
                ) => self.project_unarchived(project),
                (_, MutationKind::UnarchiveProject, Err(failure))
                    if self.project_unarchive_failed(&failure) => {}
                (_, _, Err(IntentFailure::Discarded)) => {}
                (_, kind, Err(failure)) => {
                    if crate::errors::failure_title(kind).is_some() {
                        self.notice(
                            crate::app::Severity::Error,
                            crate::app::Cause::Failed {
                                failure,
                                context: Some(kind),
                                target: Some(action.target),
                            },
                            Some(target_master(action.target)),
                        );
                    }
                }
                (_, _, Ok(_)) => {}
            }
        }
    }

    fn catalog_flow_reply(
        &mut self,
        id: IntentId,
        result: &Result<&IntentReply, IntentFailure>,
    ) -> bool {
        if self
            .layers
            .resend()
            .is_some_and(|edit| edit.sending == Some(id))
        {
            match result {
                Ok(_) => self.layers.set_resend(None),
                Err(failure) => {
                    if let Some(edit) = self.layers.resend_mut() {
                        edit.sending = None;
                    }
                    self.notice(
                        crate::app::Severity::Error,
                        crate::app::Cause::Failed {
                            failure: failure.clone(),
                            context: Some(MutationKind::EditAndResend),
                            target: self
                                .layers
                                .resend()
                                .map(|edit| Target::Session(edit.session)),
                        },
                        None,
                    );
                }
            }
            return true;
        }
        false
    }

    /// Asks `master` for its modes and profiles again.
    pub(crate) fn refresh_offers(
        &mut self,
        master: MasterId,
    ) -> Option<client_state::view::IntentId> {
        if !self
            .model
            .master(master)
            .is_some_and(|row| row.phase == MasterPhase::Ready)
        {
            return None;
        }
        let sink = self.sink.as_ref()?;
        let profiles = sink.submit(Intent::Read(ReadRequest::ListProfiles(master)));
        let info = sink.submit(Intent::Read(ReadRequest::GetMasterInfo(master)));
        let profiles = match profiles {
            Ok(id) => Some(id),
            Err(error) => {
                self.local_notice(
                    crate::app::LocalOperation::RefreshOffers,
                    error,
                    Some(crate::app::Retry::Offers(master)),
                );
                None
            }
        };
        if let Err(error) = info {
            self.local_notice(
                crate::app::LocalOperation::RefreshOffers,
                error,
                Some(crate::app::Retry::Offers(master)),
            );
        }
        profiles
    }

    pub(crate) fn profile_count_remote(&self, master: MasterId) -> Remote<usize> {
        let Remote {
            value,
            fetch,
            source,
        } = self.model.remote(&ReadRequest::ListProfiles(master));
        let value = match value.as_deref() {
            Some(IntentReply::Profiles { profiles, .. }) => Some(profiles.len()),
            Some(_) | None => None,
        };
        Remote {
            value,
            fetch,
            source,
        }
    }

    /// Drops what the shell keeps for a deleted session.
    pub(super) fn forget_session(&mut self, session: Q<SessionId>) {
        self.catalog.overrides.remove(&session);
        self.session_ui.remove(&session);
        if self.layers.resend().is_some_and(|e| e.session == session) {
            self.layers.set_resend(None);
        }
        if self.active == Some(session) {
            self.active = None;
            if let Some(next) = self.model.list.sessions.iter().find(|r| r.id != session) {
                self.switch_to(next.id);
                self.open_active();
            }
        }
    }

    /// Asks newly connected masters for their modes and profiles, and forgets
    /// overrides of sessions no longer listed.
    pub(crate) fn catalog_snapshot(&mut self, previous: &crate::model::Model) {
        self.update_archives();
        let ready: HashSet<MasterId> = self
            .model
            .masters
            .iter()
            .filter(|m| matches!(m.phase, MasterPhase::Ready))
            .map(|m| m.id)
            .collect();
        self.catalog
            .requested
            .retain(|master| ready.contains(master));
        if let Some(results) = &mut self.catalog.results {
            for master in &ready {
                let read = super::actions::search_read(*master, results.query.clone());
                if let Some(IntentReply::Sessions { rows, .. }) =
                    self.model.remote(&read).value.as_deref()
                {
                    results.rows.insert(*master, rows.clone());
                }
            }
        }
        for master in self.model.masters.iter().map(|row| row.id) {
            let profiles = self.model.remote(&ReadRequest::ListProfiles(master));
            let info = self.model.remote(&ReadRequest::GetMasterInfo(master));
            if profiles.value != previous.remote(&ReadRequest::ListProfiles(master)).value
                && let Some(IntentReply::Profiles { profiles, .. }) = profiles.value.as_deref()
            {
                self.catalog
                    .offers
                    .entry(master)
                    .or_default()
                    .profiles
                    .clone_from(profiles);
            }
            if let Some(IntentReply::MasterInfo(info)) = info.value.as_deref() {
                let offers = self.catalog.offers.entry(master).or_default();
                offers.modes.clone_from(&info.modes);
                offers.provider_kinds.clone_from(&info.provider_kinds);
            }
        }
        for master in ready {
            if self.catalog.requested.insert(master) {
                let _ = self.refresh_offers(master);
            }
        }
        let model = std::sync::Arc::clone(&self.model);
        // A session missing from a list not yet answered is not deleted.
        let answered = |session: Q<SessionId>| {
            model
                .snapshot
                .master(session.master())
                .map(|master| master.session_list_remote())
                .is_some_and(|remote| {
                    remote.source == RemoteSource::Live
                        && matches!(remote.fetch, Fetch::Idle)
                        && remote.value.is_some()
                })
        };
        self.catalog
            .overrides
            .retain(|session, _| model.row(*session).is_some() || !answered(*session));
    }
}
