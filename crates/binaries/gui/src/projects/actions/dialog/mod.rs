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
                if dialog.registering.is_none()
                    && let Some(id) = self.submit_id(Intent::Mutate(mutation))
                    && let Some(dialog) = &mut self.catalog.dialog
                {
                    dialog.registering = Some(id);
                    dialog.note = Some("Registering…".into());
                }
            }
        }
        Task::none()
    }
}
