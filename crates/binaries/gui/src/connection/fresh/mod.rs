//! Moving data an older version wrote aside, so the local master can start fresh.
use crate::prelude::*;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use iced::Task;

use super::ConnMsg;
use super::status::{Operation, Status};
use crate::app::{App, Message};

/// Whether `error` came from a master that found data of an older version.
pub(super) fn is_stale(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut next = Some(error);
    while let Some(current) = next {
        if current
            .downcast_ref::<process_base::Error>()
            .is_some_and(|found| matches!(found.kind(), process_base::ErrorKind::StaleData))
        {
            return true;
        }
        next = current.source();
    }
    false
}

/// Renames `dir` to `<dir>.old-<seconds>` (numbered if taken); nothing is deleted.
///
/// # Errors
/// [`ErrorKind::LocalState`] when the folder cannot be renamed; it stays where it was.
pub(super) fn move_aside(dir: &Path, seconds: u64) -> Result<PathBuf, Error> {
    let name = dir
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    for attempt in 0_u32.. {
        let suffix = if attempt == 0 {
            format!("{name}.old-{seconds}")
        } else {
            format!("{name}.old-{seconds}-{attempt}")
        };
        let target = dir.with_file_name(suffix);
        if target.exists() {
            continue;
        }
        return std::fs::rename(dir, &target)
            .map(|()| target)
            .map_err(|error| {
                gui_err!(
                    LocalState,
                    format!("{} could not be moved aside", dir.display()),
                    error
                )
            });
    }
    Err(gui_err!(LocalState, "no free name to move the data aside"))
}

impl App {
    /// Moves the stale data folder aside and starts the local master again.
    pub(super) fn start_fresh(&mut self) -> Task<Message> {
        let Some(Status::StaleData { dir }) = &self.connection.status else {
            return Task::none();
        };
        let dir = dir.clone();
        Task::perform(
            async move {
                let seconds = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |elapsed| elapsed.as_secs());
                tokio::task::spawn_blocking(move || move_aside(&dir, seconds).map_err(Arc::new))
                    .await
                    .unwrap_or_else(|error| {
                        Err(Arc::new(gui_err!(
                            LocalState,
                            "moving the data aside stopped",
                            error
                        )))
                    })
            },
            |result| Message::Connection(ConnMsg::FreshMoved(result)),
        )
    }

    pub(super) fn fresh_moved(&mut self, result: Result<PathBuf, Arc<Error>>) -> Task<Message> {
        match result {
            Ok(aside) => {
                tracing::info!(aside = %aside.display(), "stale data moved aside");
                self.connection.feedback(Status::MovedAside { aside });
                self.autostart_local_master()
            }
            Err(reason) => {
                self.connection
                    .feedback(Status::local(Operation::Start, reason));
                Task::none()
            }
        }
    }
}

#[cfg(test)]
mod tests;
