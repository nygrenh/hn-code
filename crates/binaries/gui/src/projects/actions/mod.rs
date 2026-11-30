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

use super::state::{CatalogMsg, MAX_TRACKED, Tracked};

mod dialog;
mod edit;
mod search;

/// Rename field id.
pub(crate) const RENAME_ID: &str = "rename-session";

impl App {
    /// Submits `intent`, tracking `tracked`; a refusal becomes the notice.
    pub(crate) fn catalog_submit(&mut self, intent: Intent, tracked: Tracked) -> bool {
        let Some(sink) = &self.sink else { return false };
        match sink.submit(intent) {
            Ok(id) => {
                self.catalog.tracked.insert(id, tracked);
                while self.catalog.tracked.len() > MAX_TRACKED {
                    drop(self.catalog.tracked.pop_first());
                }
                true
            }
            Err(error) => {
                self.notice = Some(error.to_string());
                false
            }
        }
    }

    fn mutate(&mut self, mutation: Mutation, tracked: Tracked) -> bool {
        self.catalog_submit(Intent::Mutate(mutation), tracked)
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
                    .catalog
                    .wizard
                    .as_mut()
                    .filter(|w| w.project == Some(project))
                {
                    w.flow.show(1);
                }
                return open;
            }
            CatalogMsg::Menu(session) => {
                let open = self.catalog.menu == Some(session);
                self.catalog.menu = (!open).then_some(session);
            }
            CatalogMsg::StartRename(session) => {
                let title = self
                    .model
                    .row(session)
                    .map(|row| row.title.clone())
                    .unwrap_or_default();
                self.catalog.menu = None;
                self.catalog.rename = Some((session, title));
                return operation::focus(RENAME_ID);
            }
            CatalogMsg::RenameInput(text) => {
                if let Some((_, title)) = &mut self.catalog.rename {
                    *title = text;
                }
            }
            CatalogMsg::RenameSubmit => self.rename(),
            CatalogMsg::RenameCancel => self.catalog.rename = None,
            CatalogMsg::Archive(session) => {
                self.catalog.menu = None;
                self.mutate(
                    Mutation::ArchiveSession { session },
                    Tracked::Archive(session),
                );
            }
            CatalogMsg::Unarchive(session) => {
                self.catalog.menu = None;
                self.mutate(
                    Mutation::UnarchiveSession { session },
                    Tracked::Unarchive(session),
                );
            }
            CatalogMsg::Delete(session) => {
                self.catalog.menu = None;
                self.catalog.confirm_delete = Some(session);
            }
            CatalogMsg::ConfirmDelete => {
                if let Some(session) = self.catalog.confirm_delete.take() {
                    self.mutate(
                        Mutation::DeleteSession { session },
                        Tracked::Delete(session),
                    );
                }
            }
            CatalogMsg::CancelDelete => self.catalog.confirm_delete = None,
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
                    self.mutate(switch, Tracked::Branch(session));
                }
            }
            CatalogMsg::Regenerate(session, turn) => {
                let regenerate = Mutation::Regenerate {
                    session,
                    turn,
                    overrides: self.turn_overrides(session),
                };
                if self.mutate(regenerate, Tracked::Regenerate(session)) {
                    self.follow = true;
                }
            }
            CatalogMsg::EditStart(session, turn) => return self.edit_start(session, turn),
            CatalogMsg::EditAction(action) => {
                if let Some(edit) = &mut self.catalog.edit {
                    edit.content.perform(action);
                }
            }
            CatalogMsg::EditSubmit => self.edit_submit(),
            CatalogMsg::EditCancel => self.catalog.edit = None,
        }
        Task::none()
    }

    fn rename(&mut self) {
        let Some((session, title)) = self.catalog.rename.take() else {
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
        self.mutate(
            Mutation::RenameSession { session, title },
            Tracked::Rename(session),
        );
    }
}
