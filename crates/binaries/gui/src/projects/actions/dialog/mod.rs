//! Project dialog events: the register form, rename and archive.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::Task;

use crate::app::{App, Message};

use super::super::dialog::{Dialog, DialogMsg};

impl App {
    pub(super) fn dialog_update(&mut self, message: DialogMsg) -> Task<Message> {
        if matches!(message, DialogMsg::Open) {
            if self.layers.dialog().is_none() {
                self.layers.set_dialog(Some(Dialog::default()));
            }
            return Task::none();
        }
        if self.layers.dialog().is_none() {
            return Task::none();
        }
        match message {
            DialogMsg::Open => {}
            DialogMsg::Close => self.layers.set_dialog(None),
            DialogMsg::AddProject => {
                return self.new_session_update(crate::new_session::NewSessionMsg::Open);
            }
            DialogMsg::RenameStart(project) => return self.project_rename_start(project),
            DialogMsg::Environment(project) => {
                return self.environment_update(crate::environment::EnvironmentMsg::Open(project));
            }
            DialogMsg::RenameInput(text) => {
                if let Some(edit) = self.layers.project_rename_mut() {
                    edit.name = text;
                }
            }
            DialogMsg::RenameSubmit => self.project_rename_submit(),
            DialogMsg::RenameCancel => self.layers.set_project_rename(None),
            DialogMsg::Archive(project) => self.project_archive(project),
            DialogMsg::Unarchive(project) => self.project_unarchive(project),
        }
        Task::none()
    }
}
