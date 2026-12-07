//! Outcomes of catalog intents, and per-snapshot upkeep: offers are asked of
//! each master once per connection.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::HashSet;

use client_state::re_exports::{MasterId, SessionId};
use client_state::view::{
    ClientEvent, Intent, IntentFailure, IntentReply, IntentStatus, MasterPhase, Q, ReadRequest,
    Remote,
};

use crate::app::App;

use client_state::view::{IntentId, Mutation, MutationKind, Target};

fn failure_title(kind: MutationKind) -> Option<&'static str> {
    Some(match kind {
        MutationKind::RenameSession => "Session not renamed",
        MutationKind::ArchiveSession => "Session not archived",
        MutationKind::UnarchiveSession => "Session not unarchived",
        MutationKind::DeleteSession => "Session not deleted",
        MutationKind::UpdateProject => "Project not saved",
        MutationKind::ArchiveProject => "Project not archived",
        MutationKind::UnarchiveProject => "Project not restored",
        MutationKind::SetActiveBranch => "Conversation path not changed",
        MutationKind::Regenerate => "Response not regenerated",
        MutationKind::EditAndResend => "Edited message not sent",
        MutationKind::MoveQueueItem => "Item not moved",
        MutationKind::ReplaceQueueItem => "Message not updated",
        MutationKind::SetQueueItemOptions => "Delivery options not updated",
        MutationKind::CancelQueueItem => "Item not cancelled",
        MutationKind::Retry => "Item not retried",
        MutationKind::Stop => "Work did not stop",
        MutationKind::RespondApproval
        | MutationKind::SendTurn
        | MutationKind::RegisterProject
        | MutationKind::CreateSession
        | MutationKind::SetPolicy
        | MutationKind::GenerateTitle
        | MutationKind::AddProfile
        | MutationKind::UpdateProfile
        | MutationKind::SetProfileSecret
        | MutationKind::Execute
        | MutationKind::Commit
        | MutationKind::Apply
        | MutationKind::CreateInvite
        | MutationKind::RevokeInvite
        | MutationKind::RenameDevice
        | MutationKind::RevokeDevice => return None,
    })
}

impl App {
    /// Routes terminal flow replies and notices by their affected target.
    pub(crate) fn catalog_event(&mut self, event: &ClientEvent) {
        self.wizard_event(event);
        let ClientEvent::Intent { id, status, action } = event else {
            return;
        };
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
                    if let Some(title) = failure_title(kind) {
                        self.notice = Some(format!(
                            "{title}. {}",
                            crate::errors::human_failure(&failure)
                        ));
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
        if self.profile_flow_reply(id, result) {
            return true;
        }
        if self
            .catalog
            .edit
            .as_ref()
            .is_some_and(|edit| edit.sending == Some(id))
        {
            match result {
                Ok(_) => self.catalog.edit = None,
                Err(failure) => {
                    if let Some(edit) = &mut self.catalog.edit {
                        edit.sending = None;
                    }
                    self.notice = Some(crate::errors::human_failure(failure));
                }
            }
            return true;
        }
        if let Some(dialog) = self
            .catalog
            .dialog
            .as_mut()
            .filter(|dialog| dialog.registering == Some(id))
        {
            dialog.registering = None;
            match result {
                Ok(IntentReply::Project(project, _)) => {
                    *dialog = super::Dialog {
                        master: dialog.master,
                        note: Some(format!("Registered {}", project.name)),
                        ..super::Dialog::default()
                    }
                }
                Ok(_) => dialog.note = Some("The master sent an unexpected reply".into()),
                Err(failure) => dialog.note = Some(crate::errors::human_failure(failure)),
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
        if let Some(error) = profiles.as_ref().err().or_else(|| info.as_ref().err()) {
            self.notice = Some(format!("Could not refresh model profiles: {error}"));
        }
        profiles.ok()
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
    fn forget_session(&mut self, session: Q<SessionId>) {
        self.catalog.overrides.remove(&session);
        self.session_ui.remove(&session);
        if self
            .catalog
            .edit
            .as_ref()
            .is_some_and(|e| e.session == session)
        {
            self.catalog.edit = None;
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
        self.catalog
            .overrides
            .retain(|session, _| model.row(*session).is_some());
    }
}
