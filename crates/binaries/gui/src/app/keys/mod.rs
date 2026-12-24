//! Routes keyboard input using the active layer and command bindings.
use crate::prelude::*;

use iced::keyboard::{self, Key, key::Named};
use iced::widget::operation;
use iced::{Task, event::Status};

use crate::connection::{ConnMsg, DeviceMsg};
use crate::palette::PaletteMsg;
use crate::projects::{CatalogMsg, DialogMsg, wizard::WizardMsg};
use crate::settings::SettingsMsg;
use crate::wizard::Nav;

use super::layers::{ChoiceMsg, Confirmation, Unsaved};
use super::{App, CommandId, Layer, LayerId, Message};

/// Whether [`App::key`] can act on `event`; a focused field's own keys cause no rebuild.
pub(crate) fn relevant(event: &keyboard::Event, status: Status) -> bool {
    let keyboard::Event::KeyPressed { key, modifiers, .. } = event else {
        return false;
    };
    match key.as_ref() {
        Key::Named(
            Named::Shift
            | Named::Control
            | Named::Alt
            | Named::AltGraph
            | Named::Super
            | Named::Meta,
        ) => false,
        Key::Named(Named::Escape | Named::Tab | Named::ArrowUp | Named::ArrowDown) => true,
        _ => {
            status == Status::Ignored
                || modifiers.command()
                || modifiers.control()
                || modifiers.alt()
        }
    }
}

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
                    Layer::Profiles(form) if form.wizard || form.editing_form() => {
                        self.profiles_nav(nav)
                    }
                    Layer::Wizard(_) => self.wizard_msg(WizardMsg::Nav(nav)),
                    Layer::Device(_) => self.device_update(DeviceMsg::Nav(nav)),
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

    pub(crate) fn cancel_form(&mut self, owner: LayerId) -> Task<Message> {
        if self.layers.focus_key() == Some(owner) {
            self.dismiss_layer()
        } else {
            Task::none()
        }
    }

    pub(super) fn dismiss_layer(&mut self) -> Task<Message> {
        if let Some(Layer::CloseConsent(prompt)) = self.layers.top() {
            let (window, attempt, consent) = (prompt.window, prompt.attempt, prompt.consent);
            return self.close_consent(window, attempt, consent, false);
        }
        match self.layers.top().map(|layer| self.unsaved(layer)) {
            Some(Unsaved::Busy) => return Task::none(),
            Some(Unsaved::Dirty) => {
                self.ask_discard();
                return Task::none();
            }
            Some(Unsaved::Clean) | None => {}
        }
        match self.layers.top() {
            Some(Layer::Palette(_)) => self.palette_update(PaletteMsg::Close),
            Some(Layer::Settings(_)) => self.update(Message::Settings(SettingsMsg::Close)),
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
            Some(Layer::DeviceRename(_)) => {
                self.layers.set_device_rename(None);
                Task::none()
            }
            Some(Layer::ProjectRename(_)) => self.update(Message::Catalog(CatalogMsg::Dialog(
                DialogMsg::RenameCancel,
            ))),
            Some(Layer::RevokeDevice(_)) => self.update(Message::Connection(ConnMsg::RevokeCancel)),
            Some(Layer::RemoveMaster(_)) => self.update(Message::Connection(ConnMsg::RemoveCancel)),
            Some(Layer::FolderPicker(_)) => {
                self.layers.set_folder_picker(None);
                Task::none()
            }
            Some(Layer::NewSession(_)) => {
                self.layers.set_new_session(None);
                Task::none()
            }
            Some(Layer::Defaults(_)) => {
                self.layers.set_defaults(None);
                Task::none()
            }
            Some(Layer::ModelServer(_)) => {
                self.layers.set_model_server(None);
                Task::none()
            }
            Some(Layer::Environment(_)) => {
                self.layers.set_environment(None);
                Task::none()
            }
            Some(Layer::Files(_)) => {
                self.layers.set_files(None);
                Task::none()
            }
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
                    Confirmation::Discard | Confirmation::Destructive(_) => {
                        self.layers.set_confirmation(None);
                    }
                }
                Task::none()
            }
            Some(Layer::CloseConsent(prompt)) => {
                self.close_consent(prompt.window, prompt.attempt, prompt.consent, false)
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
