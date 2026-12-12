//! Wizard keys: Tab and Shift-Tab traverse, Enter is primary, Esc requests closing.
use crate::prelude::*;

use iced::keyboard::{self, Key, key::Named};

use super::Nav;

/// The navigation `event` asks for. Meant for a raw listener, so it also sees
/// keys a focused text field already used.
pub(crate) fn nav_key(event: &iced::Event) -> Option<Nav> {
    let iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) = event else {
        return None;
    };
    if modifiers.command() || modifiers.alt() {
        return None;
    }
    match key.as_ref() {
        Key::Named(Named::Escape) => Some(Nav::Esc),
        Key::Named(Named::Enter) => Some(Nav::Primary),
        Key::Named(Named::ArrowUp) => Some(Nav::Previous),
        Key::Named(Named::ArrowDown) => Some(Nav::Next),
        Key::Named(Named::Tab) if modifiers.shift() => Some(Nav::Previous),
        Key::Named(Named::Tab) => Some(Nav::Next),
        _ => None,
    }
}
