//! Keybindings, the render thread, and terminal restore on panic.
use crate::prelude::*;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use client_state::view::Delivery;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use tokio::sync::mpsc;
use tui_inline::{
    ComposerKey, InlineOptions, InlineTerminal, TermSize, TerminalBackend, TerminalGuard,
    TerminalModes,
};

use super::transcript::streaming_steps;
use crate::tui::keys::{KeyAction, map_key};
use crate::tui::render::{RenderMsg, UiEvent, render_loop};

fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

#[test]
fn keybindings_map_to_ui_actions() {
    let none = KeyModifiers::NONE;
    let table = [
        (key(KeyCode::Esc, none), KeyAction::Stop),
        (
            key(KeyCode::Enter, none),
            KeyAction::Submit(Delivery::NextTurn),
        ),
        (
            key(KeyCode::Enter, KeyModifiers::ALT),
            KeyAction::Submit(Delivery::Steer),
        ),
        (
            key(KeyCode::Enter, KeyModifiers::SHIFT),
            KeyAction::Edit(ComposerKey::Newline),
        ),
        (
            key(KeyCode::Char('j'), KeyModifiers::CONTROL),
            KeyAction::Edit(ComposerKey::Newline),
        ),
        (
            key(KeyCode::Char('c'), KeyModifiers::CONTROL),
            KeyAction::Interrupt,
        ),
        (
            key(KeyCode::Char('d'), KeyModifiers::CONTROL),
            KeyAction::Eof,
        ),
        (
            key(KeyCode::Char('z'), KeyModifiers::CONTROL),
            KeyAction::Suspend,
        ),
        (
            key(KeyCode::Char('u'), KeyModifiers::CONTROL),
            KeyAction::Edit(ComposerKey::Clear),
        ),
        (
            key(KeyCode::Char('x'), KeyModifiers::CONTROL),
            KeyAction::Ignore,
        ),
        (
            key(KeyCode::Char('A'), KeyModifiers::SHIFT),
            KeyAction::Edit(ComposerKey::Char('A')),
        ),
        (
            key(KeyCode::Backspace, none),
            KeyAction::Edit(ComposerKey::Backspace),
        ),
        (key(KeyCode::Left, none), KeyAction::Edit(ComposerKey::Left)),
        (key(KeyCode::F(5), none), KeyAction::Ignore),
    ];
    for (event, action) in table {
        assert_eq!(map_key(&event), action, "{event:?}");
    }
    let mut release = key(KeyCode::Esc, none);
    release.kind = KeyEventKind::Release;
    assert_eq!(map_key(&release), KeyAction::Ignore);
}

/// A terminal that records every byte written.
#[derive(Clone, Debug, Default)]
struct Recorder(Arc<Mutex<Vec<u8>>>);

impl TerminalBackend for Recorder {
    fn size(&self) -> Result<TermSize, tui_inline::Error> {
        Ok(TermSize::new(60, 12))
    }

    fn write_frame(&mut self, bytes: &[u8]) -> Result<(), tui_inline::Error> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(())
    }
}

#[test]
fn render_thread_submits_input_and_quits_on_ctrl_c_with_empty_input() {
    let recorder = Recorder::default();
    let terminal = InlineTerminal::new(recorder.clone(), InlineOptions::new()).unwrap();
    let (render, messages) = mpsc::channel(64);
    let (events, mut ui_events) = mpsc::channel(8);
    let thread = std::thread::spawn(move || render_loop(terminal, messages, &events));
    let view = Arc::new(streaming_steps().pop().unwrap());
    for message in [
        RenderMsg::View(Some(view)),
        RenderMsg::Key(ComposerKey::Char('h')),
        RenderMsg::Key(ComposerKey::Char('i')),
        RenderMsg::Submit(Delivery::Steer),
        RenderMsg::Key(ComposerKey::Char('x')),
        RenderMsg::Interrupt,
        RenderMsg::Interrupt,
    ] {
        render.blocking_send(message).unwrap();
    }
    let Some(UiEvent::Submitted { text, delivery }) = ui_events.blocking_recv() else {
        panic!("input submitted first");
    };
    assert_eq!((text.as_str(), delivery), ("hi", Delivery::Steer));
    assert!(matches!(ui_events.blocking_recv(), Some(UiEvent::Quit)));
    thread.join().unwrap().unwrap();
    let written = String::from_utf8(recorder.0.lock().unwrap().clone()).unwrap();
    assert!(written.contains("More text."), "transcript drawn");
    assert!(written.ends_with("\x1b[?25h"), "cursor restored at finish");
}

/// Modes that record whether they were restored.
struct FlagModes(Arc<AtomicBool>);

impl TerminalModes for FlagModes {
    fn enter(&mut self) -> Result<(), tui_inline::Error> {
        Ok(())
    }

    fn restore(&mut self) -> Result<(), tui_inline::Error> {
        self.0.store(true, Ordering::SeqCst);
        Ok(())
    }
}

static HOOK_RESTORED: AtomicBool = AtomicBool::new(false);

fn note_restore() {
    HOOK_RESTORED.store(true, Ordering::SeqCst);
}

#[test]
fn terminal_is_restored_when_the_ui_panics() {
    crate::tui::hook::install(note_restore);
    let restored = Arc::new(AtomicBool::new(false));
    let modes = FlagModes(Arc::clone(&restored));
    let unwound = std::panic::catch_unwind(move || {
        let _guard = TerminalGuard::new(modes).unwrap();
        panic!("render bug");
    });
    assert!(unwound.is_err());
    assert!(
        HOOK_RESTORED.load(Ordering::SeqCst),
        "panic hook restored the terminal"
    );
    assert!(
        restored.load(Ordering::SeqCst),
        "guard restored its modes while unwinding"
    );
}
