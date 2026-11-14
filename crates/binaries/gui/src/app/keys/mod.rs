//! Keyboard shortcuts.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::Task;
use iced::keyboard::{self, Key, key::Named};

use crate::dock::Dir;
use crate::palette::PaletteMsg;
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
            if named == Named::Escape && self.settings_open() {
                self.settings_update(SettingsMsg::Close);
                return Task::none();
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
}
