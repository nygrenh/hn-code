//! Catalog events become intents: session management, search, projects,
//! composer overrides and branch actions.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::SessionId;
use client_state::view::{Intent, Mutation, Q, TurnOverrides};
use iced::Task;
use iced::widget::operation;

use crate::app::{App, Message};
use crate::conversation::branch;

use super::state::CatalogMsg;

pub(super) use search::search_read;

mod dialog;
mod edit;
mod search;

/// Rename field id.
pub(crate) const RENAME_ID: &str = "rename-session";

impl App {
    fn mutate(&mut self, mutation: Mutation) -> bool {
        let target = client_state::view::Target::of(&mutation);
        if self
            .model
            .pending_for(target)
            .is_some_and(|pending| pending.kind == mutation.kind())
        {
            return false;
        }
        self.submit(Intent::Mutate(mutation))
    }

    /// The overrides sent with the active composer's turns.
    pub(crate) fn turn_overrides(&self, session: Q<SessionId>) -> TurnOverrides {
        self.catalog.overrides(session)
    }

    /// Applies one catalog event.
    pub(crate) fn catalog_update(&mut self, message: CatalogMsg) -> Task<Message> {
        match message {
            CatalogMsg::Wizard(message) => return self.wizard_msg(message),
            CatalogMsg::NewSession(project) => {
                let open = self.wizard_open(super::wizard::Kind::Session, Some(project.master()));
                self.wizard_update(super::wizard::WizardMsg::Project(project));
                if let Some(w) = self
                    .layers
                    .wizard_mut()
                    .filter(|w| w.inputs().project == Some(project))
                {
                    w.flow.show(1);
                }
                return open;
            }
            CatalogMsg::Menu(session) => {
                let open = self.layers.session_menu().copied() == Some(session);
                self.layers.set_session_menu((!open).then_some(session));
            }
            CatalogMsg::StartRename(session) => {
                let title = self
                    .model
                    .row(session)
                    .map(|row| row.title.clone())
                    .unwrap_or_default();
                self.layers.set_session_menu(None);
                self.layers.set_session_rename(Some((session, title)));
                return operation::focus(RENAME_ID);
            }
            CatalogMsg::RenameInput(text) => {
                if let Some((_, title)) = self.layers.session_rename_mut() {
                    *title = text;
                }
            }
            CatalogMsg::RenameSubmit => self.rename(),
            CatalogMsg::RenameCancel => self.layers.set_session_rename(None),
            CatalogMsg::Archive(session) => {
                self.layers.set_session_menu(None);
                let before = self.session_archive_snapshot(session);
                if let Some(id) =
                    self.submit_id(Intent::Mutate(Mutation::ArchiveSession { session }))
                    && let Some(before) = before
                {
                    self.pending_archive(id, crate::app::PendingArchive::Session(before));
                }
            }
            CatalogMsg::Unarchive(session) => {
                self.layers.set_session_menu(None);
                self.mutate(Mutation::UnarchiveSession { session });
            }
            CatalogMsg::Delete(session) => {
                self.layers.set_session_menu(None);
                self.layers.set_delete_session(Some(session));
            }
            CatalogMsg::ConfirmDelete => {
                if let Some(session) = self.layers.take_delete_session() {
                    self.mutate(Mutation::DeleteSession { session });
                }
            }
            CatalogMsg::CancelDelete => self.layers.set_delete_session(None),
            CatalogMsg::ShowArchived(on) => self.catalog.show_archived = on,
            CatalogMsg::SearchSubmit => self.search_masters(),
            CatalogMsg::Dialog(m) => return self.dialog_update(m),
            CatalogMsg::PickMode(session, choice) => {
                self.catalog.overrides.entry(session).or_default().mode = choice.mode();
            }
            CatalogMsg::PickProfile(session, choice) => {
                self.catalog.overrides.entry(session).or_default().profile = choice.profile();
            }
            CatalogMsg::Branch {
                session,
                turn,
                later,
            } => {
                let leaf = self
                    .model
                    .transcript(session)
                    .and_then(|view| branch::switch_target(view, turn, later));
                if let Some(leaf) = leaf {
                    let switch = Mutation::SetActiveBranch { session, leaf };
                    self.mutate(switch);
                }
            }
            CatalogMsg::Regenerate(session, turn) => {
                let regenerate = Mutation::Regenerate {
                    session,
                    turn,
                    overrides: self.turn_overrides(session),
                };
                if self.mutate(regenerate) {
                    self.follow = true;
                }
            }
            CatalogMsg::EditStart(session, turn) => return self.edit_start(session, turn),
            CatalogMsg::EditAction(action) => {
                if let Some(edit) = self.layers.resend_mut() {
                    edit.content.perform(action);
                }
            }
            CatalogMsg::EditSubmit => self.edit_submit(),
            CatalogMsg::EditCancel => self.layers.set_resend(None),
        }
        Task::none()
    }

    fn rename(&mut self) {
        let Some((session, title)) = self.layers.take_session_rename() else {
            return;
        };
        let title = title.trim().to_owned();
        let unchanged = self
            .model
            .row(session)
            .is_some_and(|row| row.title == title);
        if title.is_empty() || unchanged {
            return;
        }
        self.mutate(Mutation::RenameSession { session, title });
    }
}
