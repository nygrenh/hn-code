//! The render thread: sole owner of the inline terminal and its composer.
//! It applies keys and views in batches and draws once per batch.
use crate::prelude::*;

use std::sync::Arc;

use client_state::view::{Delivery, SessionView};
use tokio::sync::{mpsc, oneshot};
use tui_inline::{ComposerAction, ComposerKey, InlineTerminal, TermSize, TerminalBackend};

/// What the event loop tells the render thread.
#[derive(Debug)]
pub(crate) enum RenderMsg {
    Key(ComposerKey),
    Submit(Delivery),
    Interrupt,
    Eof,
    View(Option<Arc<SessionView>>),
    Status(Option<String>),
    Notice(String),
    Resize(TermSize),
    /// Erase the live region before the process stops; answered when done.
    Suspend(oneshot::Sender<()>),
}

/// What the render thread tells the event loop.
#[derive(Debug)]
pub(crate) enum UiEvent {
    Submitted { text: String, delivery: Delivery },
    Quit,
}

/// What the next draw shows.
#[derive(Debug, Default)]
struct Shown {
    view: Option<Arc<SessionView>>,
    /// Set by a suspend; the resize sent on resume clears it.
    suspended: bool,
}

/// Runs until `messages` closes or the user quits, then erases the live region.
///
/// # Errors
///
/// [`ErrorKind::Terminal`] when the terminal cannot be written.
pub(crate) fn render_loop<B: TerminalBackend>(
    mut terminal: InlineTerminal<B>,
    mut messages: mpsc::Receiver<RenderMsg>,
    events: &mpsc::Sender<UiEvent>,
) -> Result<(), Error> {
    let mut shown = Shown::default();
    draw(&mut terminal, &shown)?;
    while let Some(first) = messages.blocking_recv() {
        let mut next = Some(first);
        while let Some(message) = next {
            if let Some(event) = apply(&mut terminal, &mut shown, message)? {
                let quit = matches!(event, UiEvent::Quit);
                // A gone event loop is shutting down anyway.
                match events.blocking_send(event) {
                    Ok(()) | Err(_) => {}
                }
                if quit {
                    // History that became final in this batch still reaches scrollback.
                    if !shown.suspended {
                        draw(&mut terminal, &shown)?;
                    }
                    return finish(terminal);
                }
            }
            next = messages.try_recv().ok();
        }
        if !shown.suspended {
            draw(&mut terminal, &shown)?;
        }
    }
    finish(terminal)
}

fn draw<B: TerminalBackend>(terminal: &mut InlineTerminal<B>, shown: &Shown) -> Result<(), Error> {
    terminal
        .draw(shown.view.as_deref())
        .map_err(|error| Error::terminal("the terminal cannot be drawn", error))
}

fn finish<B: TerminalBackend>(terminal: InlineTerminal<B>) -> Result<(), Error> {
    terminal
        .finish()
        .map_err(|error| Error::terminal("the terminal cannot be restored", error))
}

fn apply<B: TerminalBackend>(
    terminal: &mut InlineTerminal<B>,
    shown: &mut Shown,
    message: RenderMsg,
) -> Result<Option<UiEvent>, Error> {
    let empty = terminal.composer().is_empty();
    Ok(match message {
        RenderMsg::Key(key) => {
            terminal.composer_mut().apply(key);
            None
        }
        RenderMsg::Submit(delivery) => match terminal.composer_mut().apply(ComposerKey::Submit) {
            ComposerAction::Submitted(text) => Some(UiEvent::Submitted { text, delivery }),
            _ => None,
        },
        RenderMsg::Interrupt | RenderMsg::Eof if empty => Some(UiEvent::Quit),
        RenderMsg::Interrupt => {
            terminal.composer_mut().apply(ComposerKey::Clear);
            None
        }
        RenderMsg::Eof => None,
        RenderMsg::View(next) => {
            shown.view = next;
            None
        }
        RenderMsg::Status(status) => {
            terminal.live_mut().set_status(status);
            None
        }
        RenderMsg::Notice(text) => {
            terminal.notice(&text);
            None
        }
        RenderMsg::Resize(size) => {
            shown.suspended = false;
            terminal.resize(size);
            None
        }
        RenderMsg::Suspend(done) => {
            terminal
                .suspend()
                .map_err(|error| Error::terminal("the terminal cannot be suspended", error))?;
            shown.suspended = true;
            // The waiter may have given up; resuming redraws regardless.
            match done.send(()) {
                Ok(()) | Err(()) => {}
            }
            None
        }
    })
}
