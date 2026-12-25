//! Arguments of `hn-code sessions summary-choice`.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use clap::{Args, Subcommand, ValueEnum};
use client_state::re_exports::{SessionId, SummaryChoiceId};

#[derive(Debug, Subcommand)]
pub(crate) enum ChoiceCommand {
    /// Print the question that waits, and what each answer sends where and costs.
    Show(ChoiceShow),
    /// Choose the model that writes the summary, or answer the message without one. The first
    /// answer wins.
    Answer(ChoiceAnswerArgs),
}

#[derive(Debug, Args)]
pub(crate) struct ChoiceShow {
    /// The session.
    pub(crate) session: SessionId,
}

#[derive(Debug, Args)]
pub(crate) struct ChoiceAnswerArgs {
    /// The session.
    pub(crate) session: SessionId,
    /// The model that writes, or `instead`.
    #[arg(value_enum)]
    pub(crate) answer: AnswerArg,
    /// Answer only this question, as `show` prints it; without it the newest one.
    #[arg(long)]
    pub(crate) choice: Option<SummaryChoiceId>,
}

/// How the request goes on.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum AnswerArg {
    /// The model that read the conversation last writes the summary.
    Old,
    /// The model it does not fit writes the summary.
    New,
    /// The model that read the conversation last answers this message; no summary is written.
    Instead,
}
