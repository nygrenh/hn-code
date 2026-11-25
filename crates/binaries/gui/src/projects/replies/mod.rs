//! Outcomes of catalog intents, and per-snapshot upkeep: offers are asked of
//! each master once per connection.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::HashSet;

use client_state::re_exports::{MasterId, SessionId};
use client_state::view::{
    ClientEvent, Intent, IntentFailure, IntentReply, IntentStatus, MasterPhase, Q, ReadRequest,
};

use crate::app::App;

use super::state::Tracked;

/// What failed, for the notice.
fn failed_text(tracked: &Tracked) -> &'static str {
    match tracked {
        Tracked::Profiles(_) => "Model profiles could not be listed",
        Tracked::Info(_) => "Modes could not be read",
        Tracked::Search(..) => "Search failed",
        Tracked::Create(_) => "Session not created",
        Tracked::Rename(_) => "Session not renamed",
        Tracked::Archive(_) => "Session not archived",
        Tracked::Unarchive(_) => "Session not unarchived",
        Tracked::Delete(_) => "Session not deleted",
        Tracked::Register(_) => "Project not registered",
        Tracked::RenameProject(_) => "Project not renamed",
        Tracked::ArchiveProject(_) => "Project not archived",
        Tracked::UnarchiveProject(_) => "Project not unarchived",
        Tracked::Branch(_) => "Branch not switched",
        Tracked::Regenerate(_) => "Turn not regenerated",
        Tracked::Edit(..) => "Edited message not sent",
        Tracked::AddProfile(_) => "Profile not added",
        Tracked::ProfileSecret(_) => "Key not replaced",
        Tracked::UpdateProfile(_) => "Profile not saved",
        Tracked::Models(..) => "Models could not be listed",
    }
}

impl App {
    /// Applies a catalog intent's outcome; other events are ignored.
    pub(crate) fn catalog_event(&mut self, event: &ClientEvent) {
        let ClientEvent::Intent { id, status } = event else {
            return;
        };
        let done = matches!(status, IntentStatus::Completed(_) | IntentStatus::Failed(_));
        if !done {
            return;
        }
        let Some(tracked) = self.catalog.tracked.remove(id) else {
            return;
        };
        match status {
            IntentStatus::Completed(reply) => self.catalog_reply(tracked, reply),
            IntentStatus::Failed(failure) => self.catalog_failed(tracked, failure),
            _ => {}
        }
    }

    fn catalog_reply(&mut self, tracked: Tracked, reply: &IntentReply) {
        match (tracked, reply) {
            (Tracked::Profiles(master), IntentReply::Profiles { profiles, .. }) => {
                self.catalog.offers.entry(master).or_default().profiles = profiles.clone();
            }
            (Tracked::Info(master), IntentReply::MasterInfo(info)) => {
                let offers = self.catalog.offers.entry(master).or_default();
                offers.modes = info.modes.clone();
                offers.provider_kinds = info.provider_kinds.clone();
            }
            (Tracked::AddProfile(master), IntentReply::Profile(profile, _)) => {
                self.profile_added(master, profile);
            }
            (Tracked::ProfileSecret(master), IntentReply::Profile(profile, _)) => {
                self.profile_rekeyed(master, profile);
            }
            (Tracked::UpdateProfile(master), IntentReply::Profile(profile, _)) => {
                self.profile_updated(master, profile);
            }
            (Tracked::Models(_, seq), IntentReply::Models(page)) => self.models_reply(seq, page),
            (Tracked::Search(master, query), IntentReply::Sessions { rows, .. }) => {
                if let Some(results) = &mut self.catalog.results
                    && results.query == query
                {
                    results.rows.insert(master, rows.clone());
                }
            }
            (Tracked::Create(_), IntentReply::Session(row, _)) => {
                self.switch_to(row.id);
                self.open_active();
            }
            (Tracked::Delete(session), _) => self.forget_session(session),
            (Tracked::UnarchiveProject(_), IntentReply::Project(project, _)) => {
                self.project_unarchived(project);
            }
            (Tracked::Register(_), IntentReply::Project(project, _)) => {
                if let Some(dialog) = &mut self.catalog.dialog {
                    *dialog = super::Dialog {
                        master: dialog.master,
                        note: Some(format!("Registered {}", project.name)),
                        ..super::Dialog::default()
                    };
                }
            }
            _ => {}
        }
    }

    fn catalog_failed(&mut self, tracked: Tracked, failure: &IntentFailure) {
        let what = failed_text(&tracked);
        match tracked {
            // Shown once; asked again on reconnect or an explicit refresh.
            Tracked::Profiles(master) | Tracked::Info(master) => {
                tracing::warn!(%failure, "{what}");
                if self.catalog.offers_failed.insert(master) {
                    self.notice = Some(format!(
                        "{what}: {failure}. Refresh them from Model profiles"
                    ));
                }
                return;
            }
            Tracked::AddProfile(_) => {
                if let Some(form) = &mut self.profiles {
                    form.adding = false;
                    form.note = Some(format!("{what}: {failure}"));
                    return;
                }
            }
            Tracked::UnarchiveProject(_) => {
                if self.project_unarchive_failed(failure) {
                    return;
                }
            }
            Tracked::ProfileSecret(_) => {
                if self.rekey_failed(failure) {
                    return;
                }
            }
            Tracked::UpdateProfile(_) => {
                if self.update_failed(failure) {
                    return;
                }
            }
            // Shown in the form's model list, never as a notice.
            Tracked::Models(_, seq) => return self.models_failed(seq, failure),
            Tracked::Register(_) => {
                if let Some(dialog) = &mut self.catalog.dialog {
                    dialog.note = Some(format!("{what}: {failure}"));
                    return;
                }
            }
            Tracked::Edit(session, turn, text) if self.catalog.edit.is_none() => {
                let _restarted = self.catalog_update(super::CatalogMsg::EditStart(session, turn));
                if let Some(edit) = &mut self.catalog.edit {
                    edit.content = iced::widget::text_editor::Content::with_text(&text);
                }
            }
            _ => {}
        }
        self.notice = Some(format!("{what}: {failure}"));
    }

    /// Asks `master` for its modes and profiles again.
    pub(crate) fn refresh_offers(&mut self, master: MasterId) {
        self.catalog.requested.remove(&master);
        self.catalog.offers_failed.remove(&master);
        self.catalog_snapshot();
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
    pub(crate) fn catalog_snapshot(&mut self) {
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
        self.catalog
            .offers_failed
            .retain(|master| ready.contains(master));
        if self.sink.is_some() {
            for master in ready {
                if self.catalog.requested.insert(master) {
                    let profiles = Intent::Read(ReadRequest::ListProfiles(master));
                    let listed = self.catalog_submit(profiles, Tracked::Profiles(master));
                    let info = Intent::Read(ReadRequest::GetMasterInfo(master));
                    let read = self.catalog_submit(info, Tracked::Info(master));
                    if !(listed && read) {
                        self.catalog.requested.remove(&master);
                    }
                }
            }
        }
        let model = std::sync::Arc::clone(&self.model);
        self.catalog
            .overrides
            .retain(|session, _| model.row(*session).is_some());
    }
}
