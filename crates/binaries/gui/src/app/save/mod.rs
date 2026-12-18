//! Preference writes use one blocking worker at a time and keep the latest request.
use crate::prelude::*;

use std::path::PathBuf;
use std::sync::Arc;

use client_state::view::TurnOverrides;
use iced::Task;

use crate::persist::{self, ComposerDraft, ComposerOverride, UiState, WorkspaceState};
use crate::settings::Settings;

use super::{App, Event, LocalOperation, Message};

#[derive(Debug, Default)]
pub(super) struct StateWriter {
    pub(super) writing: bool,
    pending: bool,
    /// What was saved as of the last change that asked for a write.
    seen: Option<Mark>,
}

/// The saved values, with the workbench ones stood in for by its revision.
#[derive(Debug, PartialEq)]
struct Mark {
    workbench: u64,
    sidebar: bool,
    settings: Settings,
    workspace: WorkspaceState,
}

impl App {
    /// Everything that triggers a save when it changes; drafts and recovered text ride along.
    ///
    /// The literals are exhaustive so a new persisted field has to be placed here.
    fn mark(&self) -> Mark {
        let mut collapsed_projects: Vec<_> = self.collapsed.iter().copied().collect();
        collapsed_projects.sort_unstable();
        let mut composer_overrides: Vec<_> = self
            .catalog
            .overrides
            .iter()
            .filter(|(_, overrides)| **overrides != TurnOverrides::default())
            .map(|(session, overrides)| ComposerOverride {
                session: *session,
                overrides: *overrides,
            })
            .collect();
        composer_overrides.sort_by_key(|kept| kept.session);
        Mark {
            workbench: self.workbench.revision(),
            sidebar: self.sidebar,
            settings: self.appearance.settings(),
            workspace: WorkspaceState {
                active_session: self.active.or(self.restored_active),
                collapsed_projects,
                active_pane: self.workbench.shown()[self.workbench.active()]
                    .then_some(self.workbench.active()),
                composer_drafts: Vec::new(),
                composer_overrides,
                recovered_messages: Vec::new(),
                next_recovery_id: None,
            },
        }
    }

    /// The state that is saved between runs.
    pub(crate) fn capture_ui_state(&self) -> UiState {
        let mark = self.mark();
        let mut state = UiState {
            layout: self.workbench.tree().clone(),
            shown: self.workbench.shown(),
            sidebar: mark.sidebar,
            settings: mark.settings,
            layouts: self.workbench.saved().to_vec(),
            workspace: mark.workspace,
        };
        let mut drafts: Vec<_> = self
            .session_ui
            .iter()
            .filter(|(session, ui)| Some(**session) != self.active && !ui.draft.is_empty())
            .map(|(session, ui)| ComposerDraft {
                session: *session,
                text: ui.draft.clone(),
            })
            .collect();
        if let Some(session) = self.active {
            let text = self.input.text();
            if !text.is_empty() {
                drafts.push(ComposerDraft { session, text });
            }
        }
        state.workspace.composer_drafts = drafts;
        state
            .workspace
            .recovered_messages
            .clone_from(&self.workspace.recovered_messages);
        state.workspace.next_recovery_id = self.workspace.next_recovery_id;
        state
    }

    /// Takes the current view as already on disk.
    pub(super) fn mark_saved(&mut self) {
        self.writer.seen = Some(self.mark());
    }

    /// Writes if the saved view changed, whichever message changed it.
    pub(super) fn save_changes(&mut self) -> Task<Message> {
        // A divider drag is written once, on release.
        if self.state_path.is_none() || self.workbench.dragging() {
            return Task::none();
        }
        let mark = self.mark();
        if self.writer.seen.as_ref() == Some(&mark) {
            return Task::none();
        }
        self.writer.seen = Some(mark);
        self.save()
    }

    /// Schedules a preference write. An in-flight write finishes before the latest one.
    pub(crate) fn save(&mut self) -> Task<Message> {
        let Some(path) = self.state_path.clone() else {
            return Task::none();
        };
        if self.writer.writing {
            self.writer.pending = true;
            return Task::none();
        }
        self.writer.pending = false;
        self.writer.writing = true;
        let state = self.capture_ui_state();
        Task::perform(write_ui_state(path, state), Message::UiStateSaved)
    }

    pub(super) fn ui_state_saved(&mut self, result: Result<(), Arc<Error>>) -> Task<Message> {
        if !self.writer.writing {
            return Task::none();
        }
        self.writer.writing = false;
        if let Err(error) = result {
            self.report(Event::local(LocalOperation::SaveUi, error));
        }
        if self.close.frozen {
            return self.resume_close_save();
        }
        self.resume_preferences_save()
    }

    pub(super) fn resume_preferences_save(&mut self) -> Task<Message> {
        if !self.writer.writing && self.writer.pending {
            self.save()
        } else {
            Task::none()
        }
    }
}

pub(super) async fn write_ui_state(path: PathBuf, state: UiState) -> Result<(), Arc<Error>> {
    tokio::task::spawn_blocking(move || persist::save(&path, &state))
        .await
        .unwrap_or_else(|error| Err(gui_err!(LocalState, "ui state writer stopped", error)))
        .map_err(Arc::new)
}

#[cfg(test)]
mod tests;
