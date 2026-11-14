//! The inline terminal UI: history in native scrollback, a redrawn live region
//! with the composer or an approval prompt. One async loop selects over
//! terminal events, runtime updates and a frame timer; a dedicated thread owns
//! the terminal. Notifications ring the bell unless `--no-bell`.
use crate::prelude::*;

use std::collections::HashSet;
use std::time::Duration;

use client_runtime::RuntimeEvent;
use client_runtime::re_exports::MasterId;
use client_state::re_exports::{ApprovalId, SessionId};
use client_state::view::{
    AllowRule, ApprovalDecision, ClientEvent, Delivery, DeltaPreference, FollowMode, Intent,
    IntentFailure, IntentId, IntentStatus, Mutation, Notification, Q, StopRequest, TurnOverrides,
};
use crossterm::event::{Event, EventStream};
use futures_util::StreamExt;
use tokio::sync::{mpsc, oneshot};
use tokio::time::MissedTickBehavior;
use tui_inline::{
    BellPolicy, CrosstermModes, InlineOptions, InlineTerminal, ResizePolicy, StdoutBackend,
    TermSize, TerminalGuard,
};

use crate::approval::resolved_message;
use crate::args::Cli;
use crate::client::{Client, Update, session_failure};
use crate::commands::{connect, resolve_session};
use crate::config::Settings;
use keys::{KeyAction, map_key};
use render::{RenderMsg, UiEvent, render_loop};

pub(crate) mod attention;
pub(crate) mod hook;
pub(crate) mod keys;
pub(crate) mod render;
mod status;

/// Coalesced redraws: at most about 60 per second.
const FRAME: Duration = Duration::from_millis(16);
const RENDER_QUEUE: usize = 256;
/// How long quitting waits for the render thread to erase the live region.
const JOIN_GRACE: Duration = Duration::from_secs(2);

/// Opens the chosen session in the inline UI until the user quits.
///
/// # Errors
///
/// Connection failures before the UI starts; [`ErrorKind::Terminal`] when
/// the terminal cannot be driven. The terminal is restored on every path,
/// including panics (see [`hook`]).
pub(crate) async fn run(settings: &Settings, cli: &Cli) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, cli.master.as_deref()).await?;
    let resize = if cli.reflow {
        ResizePolicy::Reflow
    } else {
        ResizePolicy::Repaint
    };
    let bell = if cli.no_bell {
        BellPolicy::Off
    } else {
        BellPolicy::Ring
    };
    let result = match resolve_session(&mut client, master, cli.session).await {
        Ok(session) => {
            interactive(
                &mut client,
                master,
                session,
                InlineOptions::new().with_resize(resize).with_bell(bell),
            )
            .await
        }
        Err(error) => Err(error),
    };
    client.shutdown().await;
    result.map(|()| Exit::Success)
}

async fn interactive(
    client: &mut Client,
    master: MasterId,
    session: Q<SessionId>,
    options: InlineOptions,
) -> Result<(), Error> {
    let open = Intent::OpenSession {
        session,
        deltas: DeltaPreference::On,
        follow: FollowMode::Live,
    };
    client.handle().intent(open).map_err(Error::runtime)?;
    hook::install(hook::restore_terminal);
    let guard = enter()?;
    let (render, messages) = mpsc::channel(RENDER_QUEUE);
    let (events, mut ui_events) = mpsc::channel(16);
    let thread = std::thread::Builder::new()
        .name(String::from("tau-render"))
        .spawn(move || {
            let terminal = InlineTerminal::new(StdoutBackend::new(), options)
                .map_err(|error| Error::terminal("the terminal size cannot be read", error))?;
            render_loop(terminal, messages, &events)
        })
        .map_err(|error| cli_err!(Terminal, "the render thread cannot start", error))?;
    let mut ui = Ui {
        client,
        master,
        session,
        render,
        pending: HashSet::new(),
        answers: HashSet::new(),
        guard: Some(guard),
    };
    let looped = ui.event_loop(&mut ui_events).await;
    let Ui { render, guard, .. } = ui;
    drop(render);
    let joined = join(thread).await;
    let restored = guard.map_or(Ok(()), |guard| {
        guard
            .restore()
            .map_err(|error| Error::terminal("the terminal cannot be restored", error))
    });
    looped.and(joined).and(restored)
}

fn enter() -> Result<TerminalGuard<CrosstermModes>, Error> {
    TerminalGuard::new(CrosstermModes::new())
        .map_err(|error| Error::terminal("the terminal cannot enter raw mode", error))
}

/// Waits for the render thread, bounded; a stuck thread is left to process exit.
async fn join(thread: std::thread::JoinHandle<Result<(), Error>>) -> Result<(), Error> {
    let joined = tokio::time::timeout(
        JOIN_GRACE,
        tokio::task::spawn_blocking(move || thread.join()),
    )
    .await;
    match joined {
        Ok(Ok(Ok(result))) => result,
        Ok(Ok(Err(_panic))) => Err(cli_err!(Terminal, "the render thread panicked")),
        Ok(Err(error)) => Err(cli_err!(
            Runtime,
            "the render thread cannot be joined",
            error
        )),
        Err(_elapsed) => Err(cli_err!(Terminal, "the render thread did not stop in time")),
    }
}

/// The event loop's state; the composer lives on the render thread.
struct Ui<'a> {
    client: &'a mut Client,
    master: MasterId,
    session: Q<SessionId>,
    render: mpsc::Sender<RenderMsg>,
    /// Sends and stops whose failure is still worth a notice.
    pending: HashSet<IntentId>,
    /// Approval answers among `pending`; a failed one asks again.
    answers: HashSet<IntentId>,
    guard: Option<TerminalGuard<CrosstermModes>>,
}

impl Ui<'_> {
    async fn event_loop(&mut self, ui_events: &mut mpsc::Receiver<UiEvent>) -> Result<(), Error> {
        let mut terminal_events = EventStream::new();
        let mut frame = tokio::time::interval(FRAME);
        frame.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut dirty = true;
        loop {
            tokio::select! {
                ui = ui_events.recv() => match ui {
                    Some(UiEvent::Submitted { text, delivery }) => {
                        if !self.submit(&text, delivery).await? {
                            return Ok(());
                        }
                    }
                    Some(UiEvent::Respond { approval, decision, remember }) => {
                        self.respond(approval, decision, remember).await?;
                    }
                    Some(UiEvent::Stop) => self.stop().await?,
                    Some(UiEvent::Quit) | None => return Ok(()),
                },
                event = terminal_events.next() => match event {
                    Some(Ok(event)) => self.on_terminal(event).await?,
                    Some(Err(error)) => return Err(cli_err!(Terminal, "terminal events cannot be read", error)),
                    None => return Ok(()),
                },
                update = self.client.next_update() => {
                    dirty = true;
                    if let Update::Event(event) = update?
                        && let RuntimeEvent::Client(event) = *event
                    {
                        self.on_client(&event).await?;
                    }
                }
                _ = frame.tick(), if dirty => {
                    dirty = false;
                    self.paint().await?;
                }
            }
        }
    }

    async fn send(&self, message: RenderMsg) -> Result<(), Error> {
        self.render
            .send(message)
            .await
            .map_err(|_closed| cli_err!(Terminal, "the render thread stopped"))
    }

    async fn on_terminal(&mut self, event: Event) -> Result<(), Error> {
        match event {
            Event::Key(key) => match map_key(&key) {
                KeyAction::Edit(key) => self.send(RenderMsg::Key(key)).await,
                KeyAction::Submit(delivery) => self.send(RenderMsg::Submit(delivery)).await,
                KeyAction::Stop => self.send(RenderMsg::Escape).await,
                KeyAction::Interrupt => self.send(RenderMsg::Interrupt).await,
                KeyAction::Eof => self.send(RenderMsg::Eof).await,
                KeyAction::Suspend => self.suspend().await,
                KeyAction::Ignore => Ok(()),
            },
            Event::Paste(text) => {
                self.send(RenderMsg::Key(tui_inline::ComposerKey::Paste(text)))
                    .await
            }
            Event::Resize(cols, rows) => {
                self.send(RenderMsg::Resize(TermSize::new(cols, rows)))
                    .await
            }
            _ => Ok(()),
        }
    }

    /// Sends a message or runs a slash command; `false` quits.
    async fn submit(&mut self, text: &str, delivery: Delivery) -> Result<bool, Error> {
        match text.trim() {
            "/quit" | "/exit" => return Ok(false),
            "/stop" => self.stop().await?,
            command if command.starts_with('/') => {
                self.send(RenderMsg::Notice(format!(
                    "unknown command {command}; try /stop or /quit"
                )))
                .await?;
            }
            _ => {
                let send = Mutation::SendTurn {
                    session: self.session,
                    markdown: text.to_owned(),
                    overrides: TurnOverrides::default(),
                    delivery,
                };
                self.intent(Intent::Mutate(send)).await?;
            }
        }
        Ok(true)
    }

    async fn stop(&mut self) -> Result<(), Error> {
        let stop = Mutation::Stop {
            session: self.session,
            request: StopRequest::RunningTurn,
        };
        self.intent(Intent::Mutate(stop)).await
    }

    async fn respond(
        &mut self,
        approval: ApprovalId,
        decision: ApprovalDecision,
        remember: Option<AllowRule>,
    ) -> Result<(), Error> {
        let respond = Mutation::RespondApproval {
            session: self.session,
            approval,
            decision,
            remember,
        };
        match self.client.handle().intent(Intent::Mutate(respond)) {
            Ok(id) => {
                self.pending.insert(id);
                self.answers.insert(id);
                Ok(())
            }
            Err(error) => {
                self.send(RenderMsg::Notice(format!("not sent: {}", error.message())))
                    .await?;
                self.reprompt().await
            }
        }
    }

    /// Drops the answered prompt so the next paint asks again if still pending.
    async fn reprompt(&mut self) -> Result<(), Error> {
        self.send(RenderMsg::Approval(None)).await
    }

    async fn intent(&mut self, intent: Intent) -> Result<(), Error> {
        match self.client.handle().intent(intent) {
            Ok(id) => {
                self.pending.insert(id);
                Ok(())
            }
            Err(error) => {
                self.send(RenderMsg::Notice(format!("not sent: {}", error.message())))
                    .await
            }
        }
    }

    async fn on_client(&mut self, event: &ClientEvent) -> Result<(), Error> {
        if let ClientEvent::Intent { id, status } = event
            && self.pending.contains(id)
        {
            match status {
                IntentStatus::Failed(IntentFailure::ApprovalResolved { state, by }) => {
                    self.pending.remove(id);
                    self.answers.remove(id);
                    let own = self.client.own_device(self.master);
                    self.send(RenderMsg::Notice(resolved_message(*state, *by, own)))
                        .await?;
                }
                IntentStatus::Failed(failure) => {
                    self.pending.remove(id);
                    self.send(RenderMsg::Notice(format!("failed: {failure}")))
                        .await?;
                    if self.answers.remove(id) {
                        self.reprompt().await?;
                    }
                }
                IntentStatus::Completed(_) => {
                    self.pending.remove(id);
                    self.answers.remove(id);
                }
                _ => {}
            }
        }
        if let ClientEvent::Notify(notification) = event {
            self.notify(notification).await?;
        }
        if let Err(error) = session_failure(self.session, event) {
            self.send(RenderMsg::Notice(error.message().to_owned()))
                .await?;
        }
        Ok(())
    }

    async fn notify(&mut self, notification: &Notification) -> Result<(), Error> {
        let alert = attention::alert(notification, self.session);
        if alert.bell {
            self.send(RenderMsg::Bell).await?;
        }
        match alert.notice {
            Some(text) => self.send(RenderMsg::Notice(text)).await,
            None => Ok(()),
        }
    }

    async fn paint(&mut self) -> Result<(), Error> {
        let snapshot = self.client.handle().snapshot();
        let line = status::status_line(&snapshot, self.master, self.session);
        let view = snapshot.session(self.session).cloned();
        let approval = view.as_deref().and_then(attention::pending_approval);
        self.send(RenderMsg::View(view)).await?;
        self.send(RenderMsg::Approval(approval)).await?;
        self.send(RenderMsg::Status(Some(line))).await
    }

    /// Ctrl-Z: erase the live region, restore the terminal, stop; redraw on resume.
    async fn suspend(&mut self) -> Result<(), Error> {
        if !cfg!(unix) {
            return self
                .send(RenderMsg::Notice(String::from(
                    "suspend is not supported here",
                )))
                .await;
        }
        let (done, erased) = oneshot::channel();
        self.send(RenderMsg::Suspend(done)).await?;
        // A dropped answer means the render thread is gone; the next send reports it.
        match erased.await {
            Ok(()) | Err(_) => {}
        }
        if let Some(guard) = self.guard.take() {
            guard
                .restore()
                .map_err(|error| Error::terminal("the terminal cannot be restored", error))?;
        }
        stop_process()?;
        self.guard = Some(enter()?);
        let (cols, rows) = crossterm::terminal::size()
            .map_err(|error| cli_err!(Terminal, "the terminal size cannot be read", error))?;
        self.send(RenderMsg::Resize(TermSize::new(cols, rows)))
            .await
    }
}

/// Stops the process like the terminal's Ctrl-Z; returns once it is continued.
#[cfg(unix)]
fn stop_process() -> Result<(), Error> {
    signal_hook::low_level::raise(signal_hook::consts::SIGTSTP)
        .map_err(|error| cli_err!(Terminal, "the process cannot be suspended", error))
}

#[cfg(not(unix))]
fn stop_process() -> Result<(), Error> {
    Ok(())
}
