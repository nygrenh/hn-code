//! Catalog events become intents: session management, search, projects,
//! composer overrides and branch actions.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{SessionId, TurnId};
use client_state::view::{
    IncludeArchived, Intent, MasterPhase, Mutation, Q, ReadRequest, TurnOverrides,
};
use iced::Task;
use iced::widget::{operation, text_editor};

use crate::app::{App, Message};
use crate::conversation::branch;

use super::dialog::{Dialog, DialogMsg};
use super::state::{CatalogMsg, EditDraft, MAX_TRACKED, SEARCH_LIMIT, SearchResults, Tracked};

/// Rename field id.
pub(crate) const RENAME_ID: &str = "rename-session";
/// Longest search query, in bytes.
const MAX_QUERY: usize = 200;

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
            CatalogMsg::NewSession(project) => {
                let create = Mutation::CreateSession {
                    project,
                    title: None,
                    policy: None,
                };
                self.mutate(create, Tracked::Create(project));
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

    /// Asks every connected master for titles matching the sidebar query.
    fn search_masters(&mut self) {
        let query = self.search.trim().to_owned();
        if query.is_empty() || query.len() > MAX_QUERY {
            self.catalog.results = None;
            return;
        }
        self.catalog.results = Some(SearchResults {
            query: query.clone(),
            ..SearchResults::default()
        });
        let ready: Vec<_> = self
            .model
            .masters
            .iter()
            .filter(|m| matches!(m.phase, MasterPhase::Ready))
            .map(|m| m.id)
            .collect();
        for master in ready {
            let read = ReadRequest::SearchSessions {
                master,
                query: query.clone(),
                project: None,
                include_archived: IncludeArchived::Yes,
                limit: SEARCH_LIMIT,
            };
            self.catalog_submit(Intent::Read(read), Tracked::Search(master, query.clone()));
        }
    }

    fn dialog_update(&mut self, message: DialogMsg) -> Task<Message> {
        if matches!(message, DialogMsg::Open) {
            self.catalog.dialog.get_or_insert_with(Dialog::default);
            return Task::none();
        }
        let Some(dialog) = &mut self.catalog.dialog else {
            return Task::none();
        };
        match message {
            DialogMsg::Open => {}
            DialogMsg::Close => self.catalog.dialog = None,
            DialogMsg::Master(choice) => dialog.master = Some(choice.0),
            DialogMsg::Name(name) => dialog.name = name,
            DialogMsg::Path(path) => dialog.path = path,
            DialogMsg::Branch(branch) => dialog.branch = branch,
            DialogMsg::RenameStart(project) => return self.project_rename_start(project),
            DialogMsg::RenameInput(text) => {
                if let Some((_, name)) = &mut dialog.rename {
                    *name = text;
                }
            }
            DialogMsg::RenameSubmit => self.project_rename_submit(),
            DialogMsg::RenameCancel => dialog.rename = None,
            DialogMsg::Archive(project) => self.project_archive(project),
            DialogMsg::Unarchive(project) => self.project_unarchive(project),
            DialogMsg::Register => {
                let Some(mutation) = dialog.mutation(&self.model) else {
                    dialog.note = Some("Name, path and master are required".into());
                    return Task::none();
                };
                let master = mutation.master();
                if self.mutate(mutation, Tracked::Register(master))
                    && let Some(dialog) = &mut self.catalog.dialog
                {
                    dialog.note = Some("Registering…".into());
                }
            }
        }
        Task::none()
    }

    fn edit_start(&mut self, session: Q<SessionId>, turn: TurnId) -> Task<Message> {
        let text = self
            .model
            .transcript(session)
            .and_then(|view| view.turn(turn))
            .and_then(branch::opening_message);
        let Some(text) = text else {
            return Task::none();
        };
        let mut content = text_editor::Content::with_text(&text);
        content.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        self.catalog.edit = Some(EditDraft {
            session,
            turn,
            content,
        });
        operation::focus(crate::conversation::EDIT_ID)
    }

    fn edit_submit(&mut self) {
        let Some(edit) = &self.catalog.edit else {
            return;
        };
        let (session, turn) = (edit.session, edit.turn);
        let markdown = edit.content.text().trim().to_owned();
        if markdown.is_empty() {
            return;
        }
        let resend = Mutation::EditAndResend {
            session,
            turn,
            markdown: markdown.clone(),
            overrides: self.turn_overrides(session),
        };
        if self.mutate(resend, Tracked::Edit(session, turn, markdown)) {
            self.catalog.edit = None;
            self.follow = true;
        }
    }
}
