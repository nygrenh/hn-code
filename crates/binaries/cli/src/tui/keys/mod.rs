//! Keybindings of the inline UI: crossterm key events to UI actions.
//!
//! Enter queues the input as the next turn, Alt-Enter steers it into the
//! running turn, Shift-Enter or Ctrl-J inserts a line break, Esc stops the
//! running turn, Ctrl-C clears the input or quits when it is empty, Ctrl-D
//! quits on empty input, Ctrl-Z suspends. While an approval prompt shows, `a`
//! approves, `r` approves and remembers the shown rule, `d` opens the deny
//! reason editor, and Esc leaves that editor before it stops the turn.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::view::Delivery;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use tui_inline::ComposerKey;

/// What one key does.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum KeyAction {
    /// Edits the composer.
    Edit(ComposerKey),
    /// Submits the composer's input.
    Submit(Delivery),
    /// Stops the running turn.
    Stop,
    /// Clears the input, or quits when it is empty.
    Interrupt,
    /// Quits when the input is empty.
    Eof,
    /// Suspends the process (Ctrl-Z).
    Suspend,
    /// Nothing.
    Ignore,
}

/// Maps one key event; releases are ignored.
pub(crate) fn map_key(event: &KeyEvent) -> KeyAction {
    if event.kind == KeyEventKind::Release {
        return KeyAction::Ignore;
    }
    let control = event.modifiers.contains(KeyModifiers::CONTROL);
    let alt = event.modifiers.contains(KeyModifiers::ALT);
    let shift = event.modifiers.contains(KeyModifiers::SHIFT);
    let edit = KeyAction::Edit;
    match event.code {
        KeyCode::Esc => KeyAction::Stop,
        KeyCode::Enter if alt => KeyAction::Submit(Delivery::Steer),
        KeyCode::Enter if shift || control => edit(ComposerKey::Newline),
        KeyCode::Enter => KeyAction::Submit(Delivery::NextTurn),
        KeyCode::Char('c') if control => KeyAction::Interrupt,
        KeyCode::Char('d') if control => KeyAction::Eof,
        KeyCode::Char('z') if control => KeyAction::Suspend,
        KeyCode::Char('j') if control => edit(ComposerKey::Newline),
        KeyCode::Char('u') if control => edit(ComposerKey::Clear),
        KeyCode::Char('a') if control => edit(ComposerKey::Home),
        KeyCode::Char('e') if control => edit(ComposerKey::End),
        KeyCode::Char(_) if control || alt => KeyAction::Ignore,
        KeyCode::Char(ch) => edit(ComposerKey::Char(ch)),
        KeyCode::Tab => edit(ComposerKey::Char('\t')),
        KeyCode::Backspace => edit(ComposerKey::Backspace),
        KeyCode::Delete => edit(ComposerKey::Delete),
        KeyCode::Left => edit(ComposerKey::Left),
        KeyCode::Right => edit(ComposerKey::Right),
        KeyCode::Up => edit(ComposerKey::Up),
        KeyCode::Down => edit(ComposerKey::Down),
        KeyCode::Home => edit(ComposerKey::Home),
        KeyCode::End => edit(ComposerKey::End),
        _ => KeyAction::Ignore,
    }
}
