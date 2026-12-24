//! Composer slash commands: `/quit`, `/stop`, `/context`, `/files`, summaries, plans, and per-turn `/mode` and
//! `/model`.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_present::{SummariseText, summarise_text};
use client_state::re_exports::ProfileId;
use client_state::view::{Mode, TurnOverrides};

/// Which profile `/model` picks.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ModelChoice {
    /// The session default.
    Default,
    /// A profile by id.
    Id(ProfileId),
    /// A profile by name, resolved against the master's list.
    Name(String),
}

/// A parsed slash command.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Slash {
    Quit,
    Stop,
    /// Mode of the next turn; `None` is the session default.
    Mode(Option<Mode>),
    Model(ModelChoice),
    /// Asks again about a plan that was put aside.
    AnswerPlan,
    /// Prints how much of the model's space is used.
    Context,
    /// Asks for a summary.
    Summarise(SummariseText),
    /// Prints the summary the model reads.
    Summary,
    /// Lets the model read the older messages again.
    UndoSummary,
    /// Uses an undone summary again.
    RedoSummary,
    /// Lists a scratch folder or prints a file; empty for the scratch folder itself.
    Files(String),
    /// Prints the next part of it.
    More,
    /// Not a command this UI knows; the notice to show.
    Unknown(String),
}

/// The command `text` names, or `None` for a message to send.
pub(crate) fn parse(text: &str) -> Option<Slash> {
    let text = text.trim();
    if let Some(ask) = summarise_text(text) {
        return Some(Slash::Summarise(ask));
    }
    let command = text.strip_prefix('/')?;
    let mut words = command.split_whitespace();
    let name = words.next().unwrap_or_default();
    if name == "files" {
        // A name may hold spaces.
        return Some(Slash::Files(command.get(name.len()..)?.trim().to_owned()));
    }
    let argument = words.next();
    let extra = words.next().is_some();
    Some(match (name, argument, extra) {
        ("quit" | "exit", None, false) => Slash::Quit,
        ("stop", None, false) => Slash::Stop,
        ("mode", Some(mode), false) => match mode {
            "ask" => Slash::Mode(Some(Mode::Ask)),
            "plan" => Slash::Mode(Some(Mode::Plan)),
            "agent" => Slash::Mode(Some(Mode::Agent)),
            "default" => Slash::Mode(None),
            other => Slash::Unknown(format!(
                "unknown mode {other}; use ask, plan, agent or default"
            )),
        },
        // Short for `/mode plan`.
        ("plan", None, false) => Slash::Mode(Some(Mode::Plan)),
        ("plan", Some("answer"), false) => Slash::AnswerPlan,
        ("plan", _, _) => Slash::Unknown(String::from(
            "usage: /plan makes a plan first, /plan answer opens the last plan again",
        )),
        ("context", None, false) => Slash::Context,
        ("summary", None, false) => Slash::Summary,
        ("summary", Some("undo"), false) => Slash::UndoSummary,
        ("summary", Some("redo"), false) => Slash::RedoSummary,
        ("summary", _, _) => Slash::Unknown(String::from(
            "usage: /summary prints the summary, /summary undo lets the model read the older messages again, /summary redo uses the summary again; /summarise writes one",
        )),
        ("more", None, false) => Slash::More,
        ("model", Some("default"), false) => Slash::Model(ModelChoice::Default),
        ("model", Some(model), false) => Slash::Model(
            model
                .parse::<ProfileId>()
                .map_or_else(|_| ModelChoice::Name(model.to_owned()), ModelChoice::Id),
        ),
        ("mode" | "model", _, _) => Slash::Unknown(format!(
            "usage: /{name} {}",
            if name == "mode" {
                "ask|plan|agent|default"
            } else {
                "PROFILE|default"
            }
        )),
        _ => Slash::Unknown(format!(
            "unknown command /{name}; try /plan, /mode, /model, /context, /summarise, /summary, /files, /stop or /quit"
        )),
    })
}

/// What the next turn will use, for a notice or the status line.
pub(crate) fn next_text(next: &TurnOverrides) -> String {
    let mode = next.mode.map_or_else(
        || String::from("session mode"),
        |mode| client_present::mode(mode).headline(client_present::Case::Lower),
    );
    let profile = next.profile.map_or_else(
        || String::from("session model"),
        |profile| format!("profile {profile}"),
    );
    format!("next response: {mode}, {profile}")
}
