//! The parts of a context root.
use crate::prelude::*;

use id_base::{MessageId, ProfileId, SummaryId};
use serde::{Deserialize, Serialize};

use crate::{
    BoundedText, Content, FailureClass, SummaryMethod, Usage, WithdrawnReason,
    check::{Check, CheckMode},
};

/// The text a context root starts from. Closed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ContextSeed {
    /// The plan the event names.
    Plan,
    /// A summary.
    Summary(Box<SummarySeed>),
}

impl Check for ContextSeed {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        match self {
            Self::Plan => Ok(()),
            Self::Summary(summary) => summary.check(mode),
        }
    }
}

/// A summary, with what the run that wrote it cost.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SummarySeed {
    /// The run.
    pub summary_id: SummaryId,
    /// The summary.
    pub content: Content,
    /// How much the writer was given.
    pub method: SummaryMethod,
    /// Model requests made.
    pub requests: u16,
    /// Their usage together.
    pub usage: Usage,
    /// The model that served them.
    pub served_model: Option<BoundedText<128>>,
    /// The upstream provider that served them.
    pub served_provider: Option<BoundedText<64>>,
    /// How long the run took.
    pub latency_ms: u64,
}

impl Check for SummarySeed {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        self.content.check(mode)?;
        self.method.check(mode)?;
        self.served_model.check(mode)?;
        self.served_provider.check(mode)
    }
}

/// One covered user message that requests still carry.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct KeptMessage {
    /// The message.
    pub message_id: MessageId,
    /// Bytes kept from its start; `None` keeps all of it.
    pub kept_bytes: Option<u32>,
}

impl Check for KeptMessage {
    fn check(&self, _: CheckMode) -> Result<(), Error> {
        Ok(())
    }
}

/// Why a summary was not written. Closed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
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

impl Check for SummaryFailure {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        match self {
            Self::Model(class) => class.check(mode),
            Self::UnusableAnswer
            | Self::NotSmaller
            | Self::TooLong
            | Self::Stopped
            | Self::Interrupted => Ok(()),
        }
    }
}

/// A model a user may choose to write a summary.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ChoiceModel {
    /// Its profile.
    pub profile_id: ProfileId,
    /// The profile's provider kind.
    pub provider_kind: BoundedText<32>,
    /// The model.
    pub model: BoundedText<128>,
}

impl Check for ChoiceModel {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        self.provider_kind.check(mode)?;
        self.model.check(mode)
    }
}

/// How a question about the writer of a summary ended. Closed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ChoiceOutcome {
    /// The model that read the conversation so far writes it.
    Old,
    /// The model the conversation goes to writes it.
    New,
    /// Nobody answered, and the question no longer matters.
    Withdrawn(WithdrawnReason),
}

impl Check for ChoiceOutcome {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        match self {
            Self::Old | Self::New => Ok(()),
            Self::Withdrawn(reason) => reason.check(mode),
        }
    }
}
