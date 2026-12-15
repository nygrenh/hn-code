//! Opening, reading and confirming the folder dialog.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::FolderProblem;
use iced::Task;

use crate::app::{App, Message};

use super::read::{self, Picked};
use super::{FolderMsg, FolderPicker, FolderTarget, Shown};

impl App {
    /// Opens the dialog for `target`, starting at the home folder.
    pub(crate) fn folder_open(&mut self, target: FolderTarget, local: bool) -> Task<Message> {
        if self.layers.folder_picker().is_some() {
            return Task::none();
        }
        let start = std::env::home_dir()
            .map(|home| read::shorten(&home))
            .unwrap_or_default();
        self.layers
            .set_folder_picker(Some(FolderPicker::new(target, local, start)));
        self.folder_read()
    }

    pub(crate) fn folder_update(&mut self, message: FolderMsg) -> Task<Message> {
        let Some(picker) = self.layers.folder_picker_mut() else {
            return Task::none();
        };
        match message {
            FolderMsg::Path(text) => {
                picker.path = text;
                picker.selected = None;
                return self.folder_read();
            }
            FolderMsg::Up => {
                let parent = read::expand(&picker.path).parent().map(read::shorten);
                if let Some(parent) = parent {
                    picker.path = parent;
                    picker.selected = None;
                    return self.folder_read();
                }
            }
            FolderMsg::Row(path) => {
                let repo = matches!(&picker.shown, Shown::Listed(listing)
                    if listing.entries.iter().any(|e| e.path == path && e.repo.is_some()));
                if repo {
                    picker.selected = (picker.selected.as_ref() != Some(&path)).then_some(path);
                } else {
                    picker.path = path;
                    picker.selected = None;
                    return self.folder_read();
                }
            }
            FolderMsg::Listed(number, result) => {
                if number == picker.asked {
                    picker.shown = match result {
                        Ok(listing) => Shown::Listed(listing),
                        Err(problem) => Shown::Failed(problem),
                    };
                }
            }
            FolderMsg::Confirm => return self.folder_confirm(),
        }
        Task::none()
    }

    fn folder_read(&mut self) -> Task<Message> {
        let Some(picker) = self.layers.folder_picker_mut() else {
            return Task::none();
        };
        picker.asked = picker.asked.wrapping_add(1);
        let number = picker.asked;
        picker.shown = Shown::Loading;
        if !picker.local {
            return Task::none();
        }
        let path = picker.path.clone();
        Task::perform(
            async move { tokio::task::spawn_blocking(move || read::list(&path)).await },
            move |result| {
                Message::Folder(FolderMsg::Listed(
                    number,
                    result.unwrap_or(Err(FolderProblem::Unreadable)),
                ))
            },
        )
    }

    fn folder_confirm(&mut self) -> Task<Message> {
        let Some(picker) = self.layers.folder_picker() else {
            return Task::none();
        };
        let picked = if picker.local {
            picker.chosen()
        } else {
            picker
                .blocked()
                .is_none()
                .then(|| Picked::unchecked(&picker.path))
        };
        let Some(picked) = picked else {
            return Task::none();
        };
        let Some(picker) = self.layers.take_folder_picker() else {
            return Task::none();
        };
        self.folder_chosen(picker.target, picked);
        Task::none()
    }
}

impl App {
    /// Hands the chosen folder to whoever asked for it.
    fn folder_chosen(&mut self, target: FolderTarget, picked: Picked) {
        match target {
            FolderTarget::Setup => self.setup_folder(picked),
            FolderTarget::NewSession => self.new_session_folder(picked),
        }
    }
}
