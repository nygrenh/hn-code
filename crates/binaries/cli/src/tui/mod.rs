//! The inline terminal UI: history in native scrollback, a redrawn live region
//! with the composer or an approval prompt, and the session's queue panel. One
//! async loop selects over terminal events, runtime updates and a frame timer;
//! a dedicated thread owns the terminal. Notifications ring the bell unless
//! `--no-bell`. `/mode` and `/model` set overrides for the next turn only.
use crate::prelude::*;

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use client_present::ChoiceWatch;
use client_runtime::RuntimeEvent;
use client_runtime::re_exports::MasterId;
use client_state::re_exports::{ApprovalId, SessionId, Timestamp};
use client_state::view::{
    ClientEvent, DeltaPreference, FollowMode, Intent, IntentFailure, IntentId, IntentReply,
    IntentStatus, Notification, Q, ReadRequest, SessionChange, TurnOverrides,
};
use crossterm::event::{Event, EventStream};
use futures_util::StreamExt;
use id_base::PlanId;
use tokio::sync::{mpsc, oneshot};
use tokio::time::MissedTickBehavior;
use tui_inline::{
    BellPolicy, CrosstermModes, InlineOptions, InlineTerminal, ResizePolicy, StdoutBackend,
    TermSize, TerminalGuard,
};

use crate::approval::resolved_message;
use crate::args::Cli;
use crate::client::{Client, Update, Warnings, local_store_warning, session_failure};
use crate::commands::{connect, resolve_session};
use crate::config::Settings;
use keys::{KeyAction, map_key};
use render::{RenderMsg, UiEvent, render_loop};

pub(crate) mod actions;
pub(crate) mod args;
pub(crate) mod attention;
pub(crate) mod calls;
pub(crate) mod commands;
pub(crate) mod files;
pub(crate) mod history;
pub(crate) mod hook;
pub(crate) mod keys;
pub(crate) mod render;
pub(crate) mod status;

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
            // The terminal belongs to the UI now; it shows warnings as notices.
            client.set_warnings(Warnings::Caller);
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

/// Profile names by id, for the rejected-key footer; empty when the list cannot be read.
async fn profile_names(
    client: &mut Client,
    master: MasterId,
) -> HashMap<client_state::re_exports::ProfileId, String> {
    let read = Intent::Read(ReadRequest::ListProfiles(master));
    match client.request(read).await {
        Ok(IntentReply::Profiles { profiles, .. }) => profiles
            .into_iter()
            .map(|view| (*view.id.id(), view.name))
            .collect(),
        Ok(
            IntentReply::Done
            | IntentReply::Project(..)
            | IntentReply::Session(..)
            | IntentReply::Profile(..)
            | IntentReply::Enqueued(..)
            | IntentReply::StopAccepted(..)
            | IntentReply::Projects(..)
            | IntentReply::Sessions { .. }
            | IntentReply::SessionDetail(..)
            | IntentReply::SessionDefaults(..)
            | IntentReply::ModelServer(..)
            | IntentReply::ProjectEnvironment(..)
            | IntentReply::EnvironmentSource(..)
            | IntentReply::MasterInfo(..)
            | IntentReply::Models(..)
            | IntentReply::LocalModels(..)
            | IntentReply::ProbedLocalModels(..)
            | IntentReply::BlobChunk(..)
            | IntentReply::ScratchPage(..)
            | IntentReply::ScratchChunk(..)
            | IntentReply::Children(..)
            | IntentReply::Scripts(..)
            | IntentReply::ToolArgs(..)
            | IntentReply::ApprovalResponded(..)
            | IntentReply::PlanResponded(..)
            | IntentReply::ChoiceResponded(..)
            | IntentReply::SummaryChoice(_)
            | IntentReply::QueueItemEdited(..)
            | IntentReply::SessionDeleted(..)
            | IntentReply::Queue { .. }
            | IntentReply::Approvals { .. }
            | IntentReply::Devices(..)
            | IntentReply::Device(..)
            | IntentReply::Invites(..)
            | IntentReply::InviteCreated(..)
            | IntentReply::InviteRevoked(..)
            | IntentReply::WorkItem(..),
        )
        | Err(_) => HashMap::new(),
    }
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
    let queue = Intent::OpenQueue {
        session,
        include_terminal: 0,
    };
    client.handle().intent(queue).map_err(Error::runtime)?;
    let names = profile_names(client, master).await;
    // Printed plans stay as they are, so ask for the scratch folder first;
    // without an answer only paths that use the variable are offered.
    let detail = Intent::Read(ReadRequest::GetSession(session));
    drop(client.request(detail).await);
    let clock = status::Clock::sample().await;
    hook::install(hook::restore_terminal);
    let guard = enter()?;
    let (render, messages) = mpsc::channel(RENDER_QUEUE);
    let (events, mut ui_events) = mpsc::channel(16);
    let thread = std::thread::Builder::new()
        .name(String::from("hn-code-render"))
        .spawn(move || {
            let mut terminal = InlineTerminal::new(StdoutBackend::new(), options)
                .map_err(|error| Error::terminal("the terminal size cannot be read", error))?;
            terminal.committer_mut().set_profile_names(names);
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
        denied_together: HashSet::new(),
        selected: None,
        reopened: None,
        asked: None,
        question: ChoiceWatch::default(),
        args: None,
        calls: None,
        files: None,
        summaries: actions::summary::Summaries::default(),
        lookups: HashMap::new(),
        next: TurnOverrides::default(),
        guard: Some(guard),
        clock,
        wake: None,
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
    /// Answers of one "deny all"; losing a race on one of them needs no notice.
    denied_together: HashSet<IntentId>,
    /// The approval the user moved to; the oldest when unset or answered.
    selected: Option<ApprovalId>,
    /// The plan put aside that the user asked to answer after all.
    reopened: Option<PlanId>,
    /// The plan last asked about; a decision on it is reported.
    asked: Option<PlanId>,
    /// The question which model writes a summary.
    question: ChoiceWatch,
    /// The exact arguments of the prompt's approval.
    args: Option<args::ArgsRead>,
    /// The open calls panel.
    calls: Option<calls::Calls>,
    /// The scratch folder or file that `/files` opened last.
    files: Option<files::Files>,
    /// Summaries asked for, and the one in use when last painted.
    summaries: actions::summary::Summaries,
    /// Profile listings asked for by `/model NAME`, with the name.
    lookups: HashMap<IntentId, String>,
    /// Overrides for the next turn, set by `/mode` and `/model`.
    next: TurnOverrides,
    guard: Option<TerminalGuard<CrosstermModes>>,
    clock: status::Clock,
    /// When the render thread wants to draw again.
    wake: Option<tokio::time::Instant>,
}

impl Ui<'_> {
    async fn event_loop(&mut self, ui_events: &mut mpsc::Receiver<UiEvent>) -> Result<(), Error> {
        let mut terminal_events = EventStream::new();
        let mut frame = tokio::time::interval(FRAME);
        frame.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut clock = tokio::time::interval_at(
            tokio::time::Instant::now() + status::CLOCK_INTERVAL,
            status::CLOCK_INTERVAL,
        );
        clock.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut refresh = tokio::time::interval(calls::REFRESH);
        refresh.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut dirty = true;
        loop {
            let wake = self.wake;
            tokio::select! {
                ui = ui_events.recv() => match ui {
                    Some(UiEvent::Quit) | None => return Ok(()),
                    Some(event) => {
                        if !self.on_ui(event).await? {
                            return Ok(());
                        }
                    }
                },
                event = terminal_events.next() => match event {
                    Some(Ok(event)) => self.on_terminal(event).await?,
                    Some(Err(error)) => return Err(cli_err!(Terminal, "terminal events cannot be read", error)),
                    None => return Ok(()),
                },
                update = self.client.next_update() => {
                    dirty = true;
                    if let Update::Event(event) = update? {
                        match *event {
                            RuntimeEvent::Client(event) => self.on_client(&event).await?,
                            RuntimeEvent::Resync { .. } => {
                                self.missed_args();
                                self.missed_files().await?;
                                self.missed_summary().await?;
                            }
                            RuntimeEvent::LocalStoreFailed { master, operation, message } => {
                                let label = master.and_then(|master| self.client.label(master));
                                let text = local_store_warning(label.as_deref(), operation, &message);
                                self.send(RenderMsg::Notice(text)).await?;
                            }
                            _ => {}
                        }
                    }
                }
                _ = clock.tick() => {
                    self.clock = status::Clock::sample().await;
                    dirty = true;
                }
                () = tokio::time::sleep_until(wake.unwrap_or_else(tokio::time::Instant::now)), if wake.is_some() => {
                    self.wake = None;
                    self.send(RenderMsg::Wake).await?;
                }
                _ = refresh.tick(), if self.calls.is_some() => dirty = true,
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
                KeyAction::ToggleQueue => {
                    self.close_calls().await?;
                    self.send(RenderMsg::ToggleQueue).await
                }
                KeyAction::ToggleCalls => self.toggle_calls().await,
                KeyAction::Branch(later) => self.send(RenderMsg::Branch(later)).await,
                KeyAction::Regenerate => self.send(RenderMsg::Regenerate).await,
                KeyAction::EditLast => self.send(RenderMsg::EditLast).await,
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

    async fn on_client(&mut self, event: &ClientEvent) -> Result<(), Error> {
        if let ClientEvent::Intent { id, status, .. } = event
            && let Some(name) = self.lookups.get(id).cloned()
        {
            if matches!(status, IntentStatus::Completed(_) | IntentStatus::Failed(_)) {
                self.lookups.remove(id);
            }
            self.on_lookup(&name, status).await?;
        }
        if let ClientEvent::Intent { id, status, .. } = event {
            self.on_args(*id, status);
            self.on_calls(*id, status).await?;
            self.on_files(*id, status).await?;
            self.on_summaries(*id, status).await?;
        }
        if let ClientEvent::Intent { id, status, action } = event
            && self.pending.contains(id)
        {
            if matches!(status, IntentStatus::Completed(_) | IntentStatus::Failed(_)) {
                self.send(RenderMsg::ConflictSettled(*id)).await?;
            }
            match status {
                IntentStatus::Conflict(failure) => {
                    let text = crate::error::intent_message(
                        &IntentFailure::Conflict(failure.clone()),
                        Some(self.master),
                    );
                    self.send(RenderMsg::Conflict(*id, text)).await?;
                }
                IntentStatus::Failed(IntentFailure::ApprovalResolved { state, by }) => {
                    self.pending.remove(id);
                    self.answers.remove(id);
                    if self.denied_together.remove(id) {
                        return Ok(());
                    }
                    let own = self.client.own_device(self.master);
                    self.send(RenderMsg::Notice(resolved_message(*state, *by, own)))
                        .await?;
                }
                IntentStatus::Failed(IntentFailure::PlanRefused(refusal)) => {
                    self.pending.remove(id);
                    self.plan_refused(*refusal).await?;
                }
                IntentStatus::Failed(IntentFailure::ChoiceClosed(end)) => {
                    self.pending.remove(id);
                    self.choice_refused(*end, action.as_deref().copied())
                        .await?;
                }
                IntentStatus::Failed(failure) => {
                    self.pending.remove(id);
                    self.denied_together.remove(id);
                    self.send(RenderMsg::Notice(crate::error::intent_message(
                        failure,
                        Some(self.master),
                    )))
                    .await?;
                    if self.answers.remove(id) {
                        self.reprompt().await?;
                    }
                }
                IntentStatus::Completed(_) => {
                    self.pending.remove(id);
                    self.answers.remove(id);
                    self.denied_together.remove(id);
                }
                IntentStatus::Queued | IntentStatus::Uncertain => {}
            }
        }
        if let ClientEvent::Notify(notification) = event {
            self.notify(notification).await?;
        }
        if let ClientEvent::Session {
            session,
            change: SessionChange::PlanDecided(plan),
        } = event
            && *session == self.session
        {
            self.plan_decided(*plan).await?;
        }
        // A read that failed with the connection is tried again once the session is live.
        if let ClientEvent::Session {
            session,
            change: SessionChange::CaughtUp,
        } = event
            && *session == self.session
        {
            if self.args.as_ref().is_some_and(args::ArgsRead::failed) {
                self.args = None;
            }
            self.learn_scratch_root()?;
        }
        if let Err(error) = session_failure(self.session, event) {
            self.send(RenderMsg::Notice(error.message().to_owned()))
                .await?;
        }
        Ok(())
    }

    /// Asks where the scratch folder is if that is unknown, so later plans can offer its files.
    fn learn_scratch_root(&self) -> Result<(), Error> {
        let handle = self.client.handle();
        let snapshot = handle.snapshot();
        let known = snapshot
            .session(self.session)
            .is_some_and(|view| view.scratch_root.is_some());
        if !known {
            let read = Intent::Read(ReadRequest::GetSession(self.session));
            handle.intent(read).map_err(Error::runtime)?;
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
        let mut line = status::status_line(
            &snapshot,
            self.master,
            self.session,
            self.clock,
            Timestamp::now().ok(),
        );
        if self.next != TurnOverrides::default() {
            line.push_str("   ");
            line.push_str(&commands::next_text(&self.next));
        }
        let view = snapshot.session(self.session).cloned();
        if let Some(view) = view.as_deref() {
            self.follow_args(view);
            self.follow_calls(view);
        }
        let approval = view
            .as_deref()
            .and_then(|view| attention::pending_approval(view, self.selected, self.args.as_ref()));
        let plan = view
            .as_deref()
            .and_then(|view| self.plan_request(view, &snapshot));
        let calls = self.calls.as_ref().zip(view.as_deref());
        let calls = calls.and_then(|(calls, view)| calls.panel(view));
        let queue = snapshot.queue(self.session).cloned();
        self.follow_summaries(view.as_deref(), queue.as_deref())
            .await?;
        let question = match view.as_deref() {
            Some(view) => self.follow_choice(view, &snapshot).await?,
            None => None,
        };
        self.send(RenderMsg::View(view)).await?;
        self.send(RenderMsg::Queue(queue)).await?;
        self.send(RenderMsg::Calls(calls)).await?;
        self.send(RenderMsg::Approval(approval)).await?;
        self.send(RenderMsg::Choice(question.map(Box::new))).await?;
        self.send(RenderMsg::Plan(plan)).await?;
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
