//! What bare `hn-code` and `hn-code setup` do when a master is already registered.
use crate::prelude::*;

use std::path::PathBuf;

use tokio::sync::mpsc::UnboundedSender;
use tui_wizard::{Answers, Effect, Outcome, Select, SelectItem, Step, Wizard};

use super::driver::{Host, Update, run_on_terminal};
use super::facts::Facts;
use super::flow::{Kind, MasterChoice};
use super::ops::{ClientOps, Ops};
use super::{local_data_dir, master_choices};
use crate::config::Settings;

/// What a look at the registered master found.
#[derive(Debug)]
pub(super) enum Probe {
    /// No single master to look at, or it did not answer: nothing to offer.
    Unknown,
    /// A local master that is not running.
    Down,
    /// A running master and what it holds.
    Ready(Box<Facts>),
}

/// The master `hn-code` would use: `--master`, else the only one registered.
fn chosen<'a>(settings: &Settings, masters: &'a [MasterChoice]) -> Option<&'a MasterChoice> {
    match (settings.master(), masters) {
        (Some(wanted), _) => masters
            .iter()
            .find(|master| master.label == wanted || master.key.starts_with(wanted)),
        (None, [only]) => Some(only),
        _ => None,
    }
}

pub(super) async fn probe_master(settings: &Settings, data_dir: Option<PathBuf>) -> Probe {
    let Ok(data_dir) = local_data_dir(data_dir) else {
        return Probe::Unknown;
    };
    let Ok(masters) = master_choices(settings, &data_dir).await else {
        return Probe::Unknown;
    };
    let Some(chosen) = chosen(settings, &masters) else {
        return Probe::Unknown;
    };
    if chosen.local_down {
        return Probe::Down;
    }
    let mut ops = ClientOps::new(settings.clone(), data_dir);
    let facts = ops.open(&chosen.key).await;
    ops.shutdown().await;
    facts.map_or(Probe::Unknown, |facts| Probe::Ready(Box::new(facts)))
}

/// Whether the master bare `hn-code` would use cannot chat yet: it is stopped
/// (setup offers to start it) or lacks a model, a project or a session. An
/// unreachable or ambiguous master is not "missing"; the chat UI reports it.
pub(in crate::commands) async fn missing(settings: &Settings, data_dir: Option<PathBuf>) -> bool {
    match probe_master(settings, data_dir).await {
        Probe::Unknown => false,
        Probe::Down => true,
        Probe::Ready(facts) => lacks(&facts),
    }
}

pub(super) fn lacks(facts: &Facts) -> bool {
    facts.profiles.is_empty() || facts.projects.is_empty() || facts.sessions.is_empty()
}

/// What `hn-code setup` does next on a finished system.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum Next {
    /// Not finished: run the guided setup.
    Setup,
    /// The user has nothing to add.
    Done,
    /// Run this wizard.
    Wizard(Kind),
}

/// A summary of a finished system and a menu of what to add or change.
///
/// # Errors
///
/// [`ErrorKind::Terminal`] when the terminal cannot be driven.
pub(super) async fn menu(settings: &Settings, data_dir: Option<PathBuf>) -> Result<Next, Error> {
    let Probe::Ready(facts) = probe_master(settings, data_dir).await else {
        return Ok(Next::Setup);
    };
    if lacks(&facts) {
        return Ok(Next::Setup);
    }
    let mut wizard = menu_wizard(&facts);
    let outcome = run_on_terminal(&mut wizard, &mut Idle).await?;
    Ok(match (outcome, wizard.answers().choice("next")) {
        (Outcome::Completed, Some("profile")) => Next::Wizard(Kind::Profile),
        (Outcome::Completed, Some("project")) => Next::Wizard(Kind::Project),
        (Outcome::Completed, Some("session")) => Next::Wizard(Kind::Session),
        (Outcome::Completed, Some("invite")) => Next::Wizard(Kind::Invite),
        (Outcome::Completed, Some("policy")) => Next::Wizard(Kind::Policy),
        _ => Next::Done,
    })
}

/// "1 model, 2 projects" and so on.
pub(super) fn summary(facts: &Facts) -> String {
    let count =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    format!(
        "{}: {}, {}, {}.",
        facts.label,
        count(facts.profiles.len(), "model", "models"),
        count(facts.projects.len(), "project", "projects"),
        count(facts.sessions.len(), "session", "sessions"),
    )
}

pub(super) fn menu_wizard(facts: &Facts) -> Wizard {
    let items = [
        (
            "done",
            "Nothing, I am done",
            "Run `hn-code` to start chatting.",
        ),
        (
            "profile",
            "Add a model",
            "Another model or provider to chat with.",
        ),
        ("project", "Add a project", "Another repository to work on."),
        (
            "session",
            "Start a new session",
            "A fresh conversation in one of your projects.",
        ),
        (
            "invite",
            "Connect another device",
            "Make a one-time link for a laptop or phone.",
        ),
        (
            "policy",
            "Change a session's settings",
            "Its mode, model or how long hn-code waits for you.",
        ),
    ];
    let mut select = Select::new();
    for (key, label, text) in items {
        select = select.item(SelectItem::new(key, label).describe(text));
    }
    Wizard::new(
        "hn-code setup",
        vec![
            Step::select(
                "next",
                "Everything is set up. What would you like to do?",
                select.default_key("done"),
            )
            .help(&summary(facts)),
        ],
    )
}

/// A host with no work: the menu only asks.
pub(super) struct Idle;

impl Host for Idle {
    async fn run(
        &mut self,
        _effect: Effect,
        _answers: Answers,
        _updates: &UnboundedSender<Update>,
    ) {
    }

    fn cancel_note(&self) -> String {
        "Nothing has been changed.".to_owned()
    }
}
