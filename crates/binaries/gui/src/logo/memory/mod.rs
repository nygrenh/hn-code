//! Writes the logo's memory with one writer at a time.
use crate::prelude::*;

use std::path::PathBuf;
use std::sync::Arc;

use client_logo::Memory;
use iced::Task;

use crate::app::Message;

use super::LogoMsg;

#[derive(Debug)]
pub(crate) struct MemoryFile {
    path: Option<PathBuf>,
    /// The memory last handed to a write.
    handed: Memory,
    writing: bool,
}

impl MemoryFile {
    pub(super) fn new(path: Option<PathBuf>, stored: Memory) -> Self {
        Self {
            path,
            handed: stored,
            writing: false,
        }
    }

    /// Writes `memory` if it changed and no write is under way.
    pub(super) fn save(&mut self, memory: &Memory) -> Task<Message> {
        let Some(path) = &self.path else {
            return Task::none();
        };
        if self.writing || *memory == self.handed {
            return Task::none();
        }
        self.writing = true;
        self.handed = memory.clone();
        let (path, memory) = (path.clone(), self.handed.clone());
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || crate::persist::save_logo(&path, &memory))
                    .await
                    .unwrap_or_else(|error| {
                        Err(gui_err!(LocalState, "logo memory writer stopped", error))
                    })
                    .map_err(Arc::new)
            },
            |result| Message::Logo(LogoMsg::Saved(result)),
        )
    }

    /// A failed write costs only variety, so it is logged.
    pub(super) fn saved(&mut self, result: Result<(), Arc<Error>>) {
        self.writing = false;
        if let Err(error) = result {
            tracing::warn!(%error, "logo memory not saved");
        }
    }
}
