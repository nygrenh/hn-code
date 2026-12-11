//! Routes keyboard input using the active layer and command bindings.
use crate::prelude::*;

use iced::keyboard::{self, Key, key::Named};
use iced::widget::operation;
use iced::{Task, event::Status};

use crate::connection::{ConnMsg, DeviceMsg};
use crate::onboarding::OnbMsg;
use crate::palette::PaletteMsg;
use crate::projects::{CatalogMsg, DialogMsg, wizard::WizardMsg};
use crate::settings::SettingsMsg;
use crate::wizard::Nav;

use super::layers::{ChoiceMsg, Confirmation};
use super::{App, CommandId, Layer, Message};

impl App {
    pub(crate) fn key(&mut self, event: keyboard::Event, status: Status) -> Task<Message> {
        let keyboard::Event::KeyPressed { key, modifiers, .. } = &event else {
            return Task::none();
        };
        if key.as_ref() == Key::Named(Named::Escape) {
            return self.dismiss_layer();
        }
        if key.as_ref() == Key::Named(Named::Tab) && !modifiers.command() && !modifiers.alt() {
            return crate::wizard::focus_step(!modifiers.shift());
        }
        if let Some(layer) = self.layers.top() {
            if matches!(layer, Layer::Palette(_)) {
                return match key.as_ref() {
                    Key::Named(Named::ArrowDown) => self.palette_update(PaletteMsg::Step(1)),
                    Key::Named(Named::ArrowUp) => self.palette_update(PaletteMsg::Step(-1)),
                    Key::Named(Named::Enter) if status == Status::Ignored => {
                        self.palette_update(PaletteMsg::Submit)
                    }
                    key if CommandId::Palette.matches_key(key.clone(), *modifiers) => {
                        self.run_command(CommandId::Palette)
                    }
                    _ => Task::none(),
                };
            }
            if matches!(layer, Layer::Choices(_)) {
                return match key.as_ref() {
                    Key::Named(Named::ArrowDown) => self.choices_update(ChoiceMsg::Move(1)),
                    Key::Named(Named::ArrowUp) => self.choices_update(ChoiceMsg::Move(-1)),
                    Key::Named(Named::Enter) if status == Status::Ignored => {
                        self.choices_update(ChoiceMsg::Submit)
                    }
                    _ => Task::none(),
                };
            }
            if status == Status::Captured && key.as_ref() != Key::Named(Named::Tab) {
                return Task::none();
            }
            if let Some(nav) = crate::wizard::nav_key(&iced::Event::Keyboard(event)) {
                return match layer {
                    Layer::Profiles(form) if form.wizard => self.profiles_nav(nav),
                    Layer::Wizard(_) => self.wizard_msg(WizardMsg::Nav(nav)),
                    Layer::Device(_) => self.device_update(DeviceMsg::Nav(nav)),
                    Layer::Setup(_) => self.onboarding_update(OnbMsg::Nav(nav)),
                    _ if matches!(nav, Nav::Next | Nav::Previous) => {
                        crate::wizard::focus_step(nav == Nav::Next)
                    }
                    _ => Task::none(),
                };
            }
            return Task::none();
        }
        if status == Status::Captured {
            return Task::none();
        }
        CommandId::from_key(key.as_ref(), *modifiers)
            .map_or_else(Task::none, |id| self.run_command(id))
    }

    pub(super) fn dismiss_layer(&mut self) -> Task<Message> {
        let dirty = match self.layers.top() {
            Some(Layer::SessionRename(rename)) => self
                .model
                .row(rename.0)
                .is_some_and(|row| row.title != rename.1),
            Some(Layer::Resend(edit)) => edit.content.text().trim() != edit.original.trim(),
            Some(Layer::QueueEdit(edit)) => edit.content.text().trim() != edit.original.trim(),
            Some(Layer::Projects(dialog)) => {
                !dialog.name.trim().is_empty()
                    || !dialog.path.trim().is_empty()
                    || !dialog.branch.trim().is_empty()
            }
            Some(Layer::Rekey(rekey)) => !rekey.secret.is_blank(),
            Some(Layer::DeviceRename(edit)) => edit.dirty(),
            Some(Layer::ProjectRename(edit)) => edit.dirty(),
            Some(Layer::ApprovalEditor(edit)) => match &edit.1 {
                crate::approvals::Draft::Deny(reason) => !reason.trim().is_empty(),
                crate::approvals::Draft::Remember(_) => true,
            },
            Some(Layer::ConnectForm(form)) => !form.uri.is_blank() || !form.label.trim().is_empty(),
            Some(_) | None => false,
        };
        if dirty {
            self.ask_discard();
            return Task::none();
        }
        match self.layers.top() {
            Some(Layer::Palette(_)) => self.palette_update(PaletteMsg::Close),
            Some(Layer::Settings(_)) => self.update(Message::Settings(SettingsMsg::Close)),
            Some(Layer::Profiles(form)) if form.wizard => self.profiles_nav(Nav::Esc),
            Some(Layer::Rekey(_)) => {
                self.profiles_update(crate::profiles::ProfilesMsg::RekeyCancel)
            }
            Some(Layer::Profiles(_)) => {
                self.layers.set_profiles(None);
                Task::none()
            }
            Some(Layer::Wizard(_)) => self.wizard_msg(WizardMsg::Close),
            Some(Layer::Device(_)) => self.device_update(DeviceMsg::Nav(Nav::Esc)),
            Some(Layer::Projects(_)) => {
                self.update(Message::Catalog(CatalogMsg::Dialog(DialogMsg::Close)))
            }
            Some(Layer::Masters) => self.update(Message::Connection(ConnMsg::Close)),
            Some(Layer::ConnectForm(_)) => self.update(Message::Connection(ConnMsg::AddCancel)),
            Some(Layer::DeviceRename(_)) => self.update(Message::Connection(ConnMsg::RenameCancel)),
            Some(Layer::ProjectRename(_)) => self.update(Message::Catalog(CatalogMsg::Dialog(
                DialogMsg::RenameCancel,
            ))),
            Some(Layer::RevokeDevice(_)) => self.update(Message::Connection(ConnMsg::RevokeCancel)),
            Some(Layer::RemoveMaster(_)) => self.update(Message::Connection(ConnMsg::RemoveCancel)),
            Some(Layer::Setup(_)) => self.onboarding_update(OnbMsg::Nav(Nav::Esc)),
            Some(Layer::SessionMenu(_)) => {
                self.layers.set_session_menu(None);
                Task::none()
            }
            Some(Layer::SessionRename(_)) => self.catalog_update(CatalogMsg::RenameCancel),
            Some(Layer::DeleteSession(_)) => self.catalog_update(CatalogMsg::CancelDelete),
            Some(Layer::Resend(_)) => self.catalog_update(CatalogMsg::EditCancel),
            Some(Layer::QueueEdit(_)) => self.queue_update(crate::queue::QueueMsg::DiscardEdit),
            Some(Layer::ApprovalEditor(_)) => {
                self.layers.set_approval_editor(None);
                Task::none()
            }
            Some(Layer::Choices(_)) => self
                .layers
                .focus_key()
                .map_or_else(Task::none, |id| self.choices_update(ChoiceMsg::Close(id))),
            Some(Layer::Confirmation(confirmation)) => {
                match **confirmation {
                    Confirmation::Discard => self.layers.set_confirmation(None),
                    Confirmation::LeaveWizard => {
                        self.wizard_update(WizardMsg::Leave(crate::projects::wizard::Leave::Stay))
                    }
                }
                Task::none()
            }
            Some(Layer::Sidebar) => {
                self.layers.set_sidebar(false);
                Task::none()
            }
            None => Task::none(),
        }
    }

    pub(crate) fn restore_layer_focus(&self) -> Task<Message> {
        match self.layers.top() {
            Some(Layer::Palette(_)) => Task::none(),
            Some(Layer::Choices(_)) => self.focus_choice(),
            Some(Layer::Rekey(_)) => operation::focus("profile-api-key"),
            Some(Layer::DeviceRename(_)) => operation::focus("rename-device"),
            Some(Layer::ProjectRename(_)) => operation::focus("rename-project"),
            Some(Layer::SessionRename(_)) => operation::focus(crate::projects::RENAME_ID),
            Some(Layer::Resend(_)) => operation::focus(crate::conversation::EDIT_ID),
            Some(Layer::QueueEdit(_)) => crate::queue::focus_editor(),
            Some(_) => crate::wizard::focus_first(),
            None => operation::focus(crate::conversation::INPUT_ID),
        }
    }
}
