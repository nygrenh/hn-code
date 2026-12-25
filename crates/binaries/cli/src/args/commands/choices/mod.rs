//! Arguments of `hn-code sessions summary-choice`.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use clap::{Args, Subcommand, ValueEnum};
use client_state::re_exports::{SessionId, SummaryChoiceId};
use client_state::view::SummaryWriter;

#[derive(Debug, Subcommand)]
pub(crate) enum ChoiceCommand {
    /// Print the question that waits, and what each answer sends where and costs.
    Show(ChoiceShow),
    /// Choose the model that writes the summary. The first answer wins.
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
    /// The model.
    #[arg(value_enum)]
    pub(crate) writer: WriterArg,
    /// Answer only this question, as `show` prints it; without it the newest one.
    #[arg(long)]
    pub(crate) choice: Option<SummaryChoiceId>,
}

/// Who writes the summary.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum WriterArg {
    /// The model that read the conversation last.
    Old,
    /// The model it does not fit.
    New,
}

impl WriterArg {
    pub(crate) const fn writer(self) -> SummaryWriter {
        match self {
            Self::Old => SummaryWriter::Old,
            Self::New => SummaryWriter::New,
        }
    }
}
