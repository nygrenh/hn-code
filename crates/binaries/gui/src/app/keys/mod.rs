//! Keyboard shortcuts.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::Task;
use iced::keyboard::{self, Key, key::Named};

use crate::connection::ConnMsg;
use crate::dock::Dir;
use crate::palette::PaletteMsg;
use crate::projects::{CatalogMsg, DialogMsg};
use crate::settings::SettingsMsg;

use super::{App, Message};

impl App {
    /// Handles a key; the palette swallows keys while open.
    pub(crate) fn key(&mut self, event: keyboard::Event) -> Task<Message> {
        let keyboard::Event::KeyPressed { key, modifiers, .. } = event else {
            return Task::none();
        };
        if self.palette_open() {
            return match key.as_ref() {
                Key::Named(Named::Escape) => self.palette_update(PaletteMsg::Close),
                Key::Named(Named::ArrowDown) => self.palette_update(PaletteMsg::Step(1)),
                Key::Named(Named::ArrowUp) => self.palette_update(PaletteMsg::Step(-1)),
                Key::Named(Named::Enter) => self.palette_update(PaletteMsg::Submit),
                Key::Character("k") if modifiers.command() => {
                    self.palette_update(PaletteMsg::Toggle)
                }
                _ => Task::none(),
            };
        }
        if let Key::Named(named) = key.as_ref() {
            // An open wizard gets Escape through its own listener.
            if named == Named::Escape && self.wizard_keys_active() {
                return Task::none();
            }
            if named == Named::Escape
                && let Some(task) = self.close_top_overlay()
            {
                return task;
            }
            if modifiers.alt() && modifiers.shift() {
                let dir = match named {
                    Named::ArrowLeft => Some(Dir::Left),
                    Named::ArrowRight => Some(Dir::Right),
                    Named::ArrowUp => Some(Dir::Up),
                    Named::ArrowDown => Some(Dir::Down),
                    _ => None,
                };
                if let Some(dir) = dir {
                    return self.update(Message::MovePane(dir));
                }
            }
        }
        if !modifiers.command() {
            return Task::none();
        }
        match key.as_ref() {
            Key::Character("k") => self.palette_update(PaletteMsg::Toggle),
            Key::Character("b") => self.update(Message::ToggleSidebar),
            Key::Character("t") => self.update(Message::ToggleTheme),
            Key::Character(",") => {
                self.settings_update(SettingsMsg::Toggle);
                Task::none()
            }
            _ => Task::none(),
        }
    }

    /// Closes the topmost open overlay: settings, profiles, the projects dialog, masters.
    fn close_top_overlay(&mut self) -> Option<Task<Message>> {
        if self.settings_open() {
            self.settings_update(SettingsMsg::Close);
            Some(Task::none())
        } else if self.catalog.wizard.as_ref().is_some_and(|w| !w.away) {
            self.wizard_update(crate::projects::wizard::WizardMsg::Close);
            Some(Task::none())
        } else if self.profiles.is_some() {
            self.profiles = None;
            Some(Task::none())
        } else if self.catalog.dialog.is_some() {
            Some(self.update(Message::Catalog(CatalogMsg::Dialog(DialogMsg::Close))))
        } else if self.connection.open {
            Some(self.update(Message::Connection(ConnMsg::Close)))
        } else {
            None
        }
    }
}
