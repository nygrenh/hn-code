//! The terminal loop that runs a [`Wizard`] and the work its effects ask for.
use crate::prelude::*;

use std::collections::VecDeque;
use std::io::IsTerminal;
use std::time::Duration;

use crossterm::event::EventStream;
use futures_util::StreamExt;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tui_wizard::{
    Answers, Backend, Done, Effect, Input, Key, Outcome, PhaseState, SearchRow, SelectItem,
    StdoutBackend, Terminal, TerminalGuard, Wizard,
};

/// Spinner speed.
const TICK: Duration = Duration::from_millis(100);

/// Whether stdin, stdout and stderr are a capable terminal.
pub(in crate::commands) fn interactive() -> bool {
    std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && std::io::stderr().is_terminal()
        && std::env::var("TERM").map_or(true, |term| term != "dumb")
}

/// A change a host makes to the running wizard.
#[derive(Debug)]
pub(in crate::commands::setup) enum Update {
    Rows(&'static str, Vec<SearchRow>),
    MoreRows(&'static str, Vec<SearchRow>, bool),
    LoadFailed(&'static str, String),
    Phase(&'static str, usize, PhaseState),
    Phases(&'static str, Vec<String>),
    Items(&'static str, Vec<SelectItem>),
    Default(&'static str, String),
    Text(&'static str, String),
    Finish(&'static str, Done),
    Reject(&'static str, String),
}

impl Update {
    pub(in crate::commands::setup) fn apply(self, wizard: &mut Wizard) {
        match self {
            Self::Rows(id, rows) => {
                wizard.set_rows(id, rows);
            }
            Self::MoreRows(id, rows, more) => {
                wizard.append_rows(id, rows, more);
            }
            Self::LoadFailed(id, message) => {
                wizard.set_load_failed(id, &message);
            }
            Self::Phase(id, index, state) => {
                wizard.set_phase(id, index, state);
            }
            Self::Phases(id, labels) => {
                let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
                wizard.set_phases(id, &labels);
            }
            Self::Items(id, items) => {
                wizard.set_select_items(id, items);
            }
            Self::Default(id, key) => {
                wizard.set_select_default(id, &key);
            }
            Self::Text(id, text) => {
                wizard.set_text(id, &text);
            }
            Self::Finish(id, done) => {
                wizard.set_done(id, done);
            }
            Self::Reject(id, message) => {
                wizard.reject(id, &message);
            }
        }
    }
}

/// Work behind a wizard's effects.
pub(in crate::commands::setup) trait Host {
    /// Does the work of `effect`, reporting through `updates` in order.
    /// Dropping the future cancels it; a started change may still apply.
    async fn run(&mut self, effect: Effect, answers: Answers, updates: &UnboundedSender<Update>);

    /// Plain words for the cancel confirmation: what already exists.
    fn cancel_note(&self) -> String;
}

/// Where terminal input comes from.
pub(in crate::commands::setup) trait Source {
    /// The next input; an error when the terminal input ended.
    async fn next(&mut self) -> Result<Input, Error>;
}

struct Events(EventStream);

impl Source for Events {
    async fn next(&mut self) -> Result<Input, Error> {
        loop {
            let event = self
                .0
                .next()
                .await
                .ok_or_else(|| cli_err!(Terminal, "terminal input ended"))?
                .map_err(|error| cli_err!(Terminal, "terminal cannot be read", error))?;
            if let Some(input) = Input::from_crossterm(event) {
                return Ok(input);
            }
        }
    }
}

/// Runs `wizard` on the real terminal until it completes or is cancelled.
///
/// The terminal is restored on every path, including errors and panics.
///
/// # Errors
///
/// [`ErrorKind::Terminal`] when the terminal cannot be driven.
pub(in crate::commands::setup) async fn run_on_terminal<H: Host>(
    wizard: &mut Wizard,
    host: &mut H,
) -> Result<Outcome, Error> {
    let guard = TerminalGuard::enter().map_err(|error| cli_err!(Terminal, "no terminal", error))?;
    let result = drive(
        wizard,
        host,
        &mut Events(EventStream::new()),
        &mut Terminal::new(StdoutBackend),
    )
    .await;
    guard
        .restore()
        .map_err(|error| cli_err!(Terminal, "terminal could not be restored", error))?;
    result
}

/// The loop: draw, run pending effects, read input.
///
/// # Errors
///
/// [`ErrorKind::Terminal`] when drawing or reading fails.
pub(in crate::commands::setup) async fn drive<H: Host, S: Source, B: Backend>(
    wizard: &mut Wizard,
    host: &mut H,
    source: &mut S,
    terminal: &mut Terminal<B>,
) -> Result<Outcome, Error> {
    let mut pending: VecDeque<Effect> = wizard.take_effects().into();
    let mut ticks = tokio::time::interval(TICK);
    loop {
        wizard.set_cancel_note(&host.cancel_note());
        terminal
            .draw(wizard)
            .map_err(|error| cli_err!(Terminal, "terminal cannot be written", error))?;
        if let Some(outcome) = wizard.outcome() {
            return Ok(outcome);
        }
        if let Some(effect) = pending.pop_front() {
            work(
                wizard,
                host,
                source,
                terminal,
                &mut ticks,
                effect,
                &mut pending,
            )
            .await?;
            continue;
        }
        tokio::select! {
            input = source.next() => pending.extend(wizard.handle(input?)),
            _ = ticks.tick() => pending.extend(wizard.handle(Input::Tick)),
        }
    }
}

async fn work<H: Host, S: Source, B: Backend>(
    wizard: &mut Wizard,
    host: &mut H,
    source: &mut S,
    terminal: &mut Terminal<B>,
    ticks: &mut tokio::time::Interval,
    effect: Effect,
    pending: &mut VecDeque<Effect>,
) -> Result<(), Error> {
    let (sender, mut receiver): (_, UnboundedReceiver<Update>) = unbounded_channel();
    let answers = wizard.answers().clone();
    let run = host.run(effect, answers, &sender);
    tokio::pin!(run);
    loop {
        tokio::select! {
            biased;
            () = &mut run => break,
            Some(update) = receiver.recv() => {
                update.apply(wizard);
                pending.extend(wizard.take_effects());
            }
            input = source.next() => match input? {
                // While work runs only the cancel prompt listens.
                Input::Key(key) if wizard.confirming_cancel() || key == Key::Ctrl('c') => {
                    pending.extend(wizard.handle(Input::Key(key)));
                }
                _ => {}
            },
            _ = ticks.tick() => { wizard.handle(Input::Tick); }
        }
        terminal
            .draw(wizard)
            .map_err(|error| cli_err!(Terminal, "terminal cannot be written", error))?;
        if wizard.outcome().is_some() {
            return Ok(());
        }
    }
    while let Ok(update) = receiver.try_recv() {
        update.apply(wizard);
    }
    pending.extend(wizard.take_effects());
    Ok(())
}
