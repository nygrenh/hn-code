//! Project dialog events: the register form, rename and archive.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::Task;

use crate::app::{App, Message};

use super::super::dialog::{Dialog, DialogMsg};
use client_state::view::Intent;

impl App {
    pub(super) fn dialog_update(&mut self, message: DialogMsg) -> Task<Message> {
        if matches!(message, DialogMsg::Open) {
            if self.layers.dialog().is_none() {
                self.layers.set_dialog(Some(Dialog::default()));
            }
            return Task::none();
        }
        let Some(dialog) = self.layers.dialog_mut() else {
            return Task::none();
        };
        match message {
            DialogMsg::Open => {}
            DialogMsg::Close => self.layers.set_dialog(None),
            DialogMsg::Master(choice) => dialog.master = Some(choice.0),
            DialogMsg::Name(name) => dialog.name = name,
            DialogMsg::Path(path) => dialog.path = path,
            DialogMsg::Branch(branch) => dialog.branch = branch,
            DialogMsg::RenameStart(project) => return self.project_rename_start(project),
            DialogMsg::RenameInput(text) => {
                if let Some(edit) = self.layers.project_rename_mut() {
                    edit.name = text;
                }
            }
            DialogMsg::RenameSubmit => self.project_rename_submit(),
            DialogMsg::RenameCancel => self.layers.set_project_rename(None),
            DialogMsg::Archive(project) => self.project_archive(project),
            DialogMsg::Unarchive(project) => self.project_unarchive(project),
            DialogMsg::Register => {
                let Some(mutation) = dialog.mutation(&self.model) else {
                    dialog.note = Some("Name, path and master are required".into());
                    return Task::none();
                };
                if dialog.registering.is_none()
                    && let Some(id) = self.submit_id(Intent::Mutate(mutation))
                    && let Some(dialog) = self.layers.dialog_mut()
                {
                    dialog.registering = Some(id);
                    dialog.note = Some("Registering…".into());
                }
            }
        }
        Task::none()
    }
}
