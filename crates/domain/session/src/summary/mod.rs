//! The runs that write context summaries: why one starts and how it ends.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use event_records::EventSeq;
use id_base::{ItemId, SummaryChoiceId, SummaryId};
use work_queue::{FailureClass, StateKind, SummaryFocus};

use crate::{ContextSummaryFailed, ContextSummaryStarted, RootPlace, SummaryRun};

/// What started a summary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SummaryCause {
    /// The context reached its trigger inside a turn.
    Automatic,
    /// The provider refused a request of the turn for its size.
    Overflow,
    /// A user asked for it.
    Command {
        /// What it should pay attention to.
        focus: Option<SummaryFocus>,
    },
}

/// Why a summary was not written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SummaryFailure {
    /// The model could not be called, or its call failed.
    Model(FailureClass),
    /// Two answers in a row were cut off, empty, or not a summary.
    UnusableAnswer,
    /// The summary would not have been shorter than what it replaces.
    NotSmaller,
    /// The conversation is too long for this model, even in parts.
    TooLong,
    /// A user stopped it.
    Stopped,
    /// The master stopped while it ran.
    Interrupted,
}

impl SummaryFailure {
    /// Returns the class of a work item that failed for this.
    pub const fn item_class(self) -> FailureClass {
        match self {
            Self::Model(class) => class,
            _ => FailureClass::SummaryFailed,
        }
    }

    /// Returns the terminal state of the item of a command.
    pub(crate) const fn item_state(self) -> StateKind {
        match self {
            Self::Stopped => StateKind::Stopped,
            Self::Interrupted => StateKind::Interrupted,
            Self::Model(_) | Self::UnusableAnswer | Self::NotSmaller | Self::TooLong => {
                StateKind::Failed
            }
        }
    }
}

/// A run that has not ended: what validation and recovery need.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OpenSummary {
    /// The run.
    pub summary_id: SummaryId,
    /// The `summarise` item, or the item of the turn it runs in.
    pub item_id: ItemId,
    /// Where its root will be.
    pub place: RootPlace,
    /// The answer that chose its writer.
    pub choice: Option<SummaryChoiceId>,
}

impl OpenSummary {
    /// Whether the run is the whole work of its item.
    pub const fn is_command(&self) -> bool {
        matches!(self.place, RootPlace::AfterTurn(_))
    }
}

/// The start of one `context_summaries` row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SummaryRecord {
    /// The event's values.
    pub event: ContextSummaryStarted,
    /// The event.
    pub started_seq: EventSeq,
}

/// How a run ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SummaryEnd {
    /// It wrote the summary of a root.
    Completed(SummaryRun),
    /// It wrote none.
    Failed(ContextSummaryFailed),
}

impl SummaryEnd {
    /// Whether the run came to its own end. One that was stopped or interrupted may run again
    /// with the same writer.
    pub const fn is_final(&self) -> bool {
        match self {
            Self::Completed(_) => true,
            Self::Failed(failed) => !matches!(
                failed.failure,
                SummaryFailure::Stopped | SummaryFailure::Interrupted
            ),
        }
    }
}
