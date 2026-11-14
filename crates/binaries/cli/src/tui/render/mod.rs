//! The render thread: sole owner of the inline terminal and its composer.
//! It applies keys and views in batches and draws once per batch.
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::ApprovalId;
use client_state::view::{AllowRule, ApprovalDecision, Delivery, SessionView};
use tokio::sync::{mpsc, oneshot};
use tui_inline::{
    ApprovalRequest, ComposerAction, ComposerKey, InlineTerminal, PromptAction, PromptKey,
    TermSize, TerminalBackend,
};

/// The approval the prompt shows, with the rule approve-and-remember adds.
#[derive(Clone, Debug)]
pub(crate) struct PendingApproval {
    pub(crate) request: ApprovalRequest,
    pub(crate) rule: Option<AllowRule>,
}

/// What the event loop tells the render thread.
#[derive(Debug)]
pub(crate) enum RenderMsg {
    Key(ComposerKey),
    Submit(Delivery),
    /// Esc: leaves the deny reason editor, else stops the running turn.
    Escape,
    Interrupt,
    Eof,
    View(Option<Arc<SessionView>>),
    /// The approval to prompt for, if any.
    Approval(Option<PendingApproval>),
    Status(Option<String>),
    Notice(String),
    /// Ring the terminal bell, unless turned off.
    Bell,
    Resize(TermSize),
    /// Erase the live region before the process stops; answered when done.
    Suspend(oneshot::Sender<()>),
}

/// What the render thread tells the event loop.
#[derive(Debug)]
pub(crate) enum UiEvent {
    Submitted {
        text: String,
        delivery: Delivery,
    },
    Respond {
        approval: ApprovalId,
        decision: ApprovalDecision,
        remember: Option<AllowRule>,
    },
    Stop,
    Quit,
}

/// What the next draw shows.
#[derive(Debug, Default)]
struct Shown {
    view: Option<Arc<SessionView>>,
    approval: Option<PendingApproval>,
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

/// The answer a prompt key chose, if any.
fn answer(shown: &Shown, action: PromptAction) -> Option<UiEvent> {
    let pending = shown.approval.as_ref()?;
    let approval = pending.request.approval();
    match action {
        PromptAction::Approve { remember } => Some(UiEvent::Respond {
            approval,
            decision: ApprovalDecision::Approve,
            remember: remember.then(|| pending.rule.clone()).flatten(),
        }),
        PromptAction::Deny { reason } => Some(UiEvent::Respond {
            approval,
            decision: ApprovalDecision::Deny { reason },
            remember: None,
        }),
        _ => None,
    }
}

fn apply<B: TerminalBackend>(
    terminal: &mut InlineTerminal<B>,
    shown: &mut Shown,
    message: RenderMsg,
) -> Result<Option<UiEvent>, Error> {
    let empty = terminal.composer().is_empty();
    let prompting = terminal.prompt().is_some();
    Ok(match message {
        RenderMsg::Key(key) if prompting => {
            let action = terminal.prompt_key(PromptKey::Key(key));
            answer(shown, action)
        }
        RenderMsg::Key(key) => {
            terminal.composer_mut().apply(key);
            None
        }
        RenderMsg::Submit(_) if prompting => {
            let action = terminal.prompt_key(PromptKey::Key(ComposerKey::Submit));
            answer(shown, action)
        }
        RenderMsg::Submit(delivery) => match terminal.composer_mut().apply(ComposerKey::Submit) {
            ComposerAction::Submitted(text) => Some(UiEvent::Submitted { text, delivery }),
            _ => None,
        },
        RenderMsg::Escape => match terminal.prompt_key(PromptKey::Cancel) {
            PromptAction::Unhandled => Some(UiEvent::Stop),
            _ => None,
        },
        RenderMsg::Approval(approval) => {
            terminal.set_approval(approval.as_ref().map(|pending| pending.request.clone()));
            shown.approval = approval;
            None
        }
        RenderMsg::Bell => {
            terminal
                .bell()
                .map_err(|error| Error::terminal("the terminal bell cannot be rung", error))?;
            None
        }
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
