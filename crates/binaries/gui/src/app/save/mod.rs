//! Preference writes use one blocking worker at a time and keep the latest request.
use crate::prelude::*;

use std::path::PathBuf;
use std::sync::Arc;

use iced::Task;

use crate::persist::{self, UiState};

use super::{App, LocalOperation, Message};

#[derive(Debug, Default)]
pub(super) struct StateWriter {
    pub(super) writing: bool,
    pending: bool,
}

impl App {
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
            self.local_notice(LocalOperation::SaveUi, error, None);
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
