//! The question which model writes a summary (0x050F to 0x0512). Asked and closed questions
//! also arrive as session events.
use crate::prelude::*;

use id_base::{
    IdempotencyKey, ItemId, ProfileId, ServerAddress, SessionId, SummaryChoiceId, TurnId,
};
use serde::{Deserialize, Serialize};

use crate::msg::profile::MAX_MODEL;
use crate::types::{
    ChoiceEvidenceCode, ChoiceWorkCode, MAX_NAME, ModelUnusableCode, Replayed, SummaryMethodCode,
    SummaryWriterCode, WireActor, WithdrawnReasonCode,
};
use crate::validate::{opt_text, text};

/// Answers a question; first writer wins (0x050F).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RespondSummaryChoice {
    /// The session.
    pub session_id: SessionId,
    /// The question.
    pub choice_id: SummaryChoiceId,
    /// Which of its two models writes.
    pub writer: SummaryWriterCode,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
}

/// Answer to `RespondSummaryChoice` (0x0510).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SummaryChoiceResponded {
    /// The question.
    pub choice_id: SummaryChoiceId,
    /// The recorded answer.
    pub writer: SummaryWriterCode,
    /// Replay marker.
    pub replayed: Replayed,
}

/// Reads a question and what each answer means now (0x0511).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadSummaryChoice {
    /// The session.
    pub session_id: SessionId,
    /// The question.
    pub choice_id: SummaryChoiceId,
}

/// One of the two models of a question.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChoiceModelW {
    /// The profile.
    pub profile_id: ProfileId,
    /// Its provider kind when the question was asked, 1..64 bytes.
    pub provider_kind: String,
    /// The model, 1..128 bytes.
    pub model: String,
}

/// What a summary by one model would take now.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SummaryForecastW {
    /// How much the model is given.
    pub method: SummaryMethodCode,
    /// Requests to the model.
    pub requests: u16,
    /// Estimated input tokens of all of them.
    pub input_tokens: u64,
    /// Most output tokens of all of them.
    pub output_tokens: u64,
    /// What the provider charges.
    pub cost: SummaryCostW,
}

/// What the provider charges for a summary. Variant order is append-only.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum SummaryCostW {
    /// No price is known.
    Unknown,
    /// Nothing: the model runs on the master's own machine or network.
    NoCharge,
    /// At most this many picodollars by the listed prices.
    UpTo(u64),
}

/// Whether a model can write the summary. Variant order is append-only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum WriterOutlookW {
    /// It can.
    Ready {
        /// Where the conversation is sent.
        server: ServerAddress,
        /// What that takes.
        forecast: SummaryForecastW,
    },
    /// The conversation is too long for it, even in parts.
    TooLong {
        /// Its server.
        server: ServerAddress,
    },
    /// It cannot be used.
    Unusable {
        /// Why.
        reason: ModelUnusableCode,
        /// The model its profile names now, when that is the reason.
        model: Option<String>,
    },
}

/// Where a question stands. Variant order is append-only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum SummaryChoiceStateW {
    /// It waits for an answer.
    Open {
        /// What goes on after the answer.
        work: ChoiceWorkCode,
        /// The model that read the conversation last.
        old: WriterOutlookW,
        /// The model it does not fit.
        new: WriterOutlookW,
    },
    /// Somebody chose.
    Answered {
        /// The answer.
        writer: SummaryWriterCode,
        /// Who chose.
        by: WireActor,
    },
    /// It ended without an answer.
    Withdrawn {
        /// Why.
        reason: WithdrawnReasonCode,
    },
}

/// Answer to `ReadSummaryChoice` (0x0512).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SummaryChoiceInfo {
    /// The question.
    pub choice_id: SummaryChoiceId,
    /// The queued item that waits.
    pub item_id: ItemId,
    /// The end of the conversation it is about.
    pub leaf_turn_id: TurnId,
    /// The model that read the conversation last.
    pub old: ChoiceModelW,
    /// The model it does not fit.
    pub new: ChoiceModelW,
    /// Estimated tokens of the conversation.
    pub conversation_tokens: u64,
    /// The most input tokens the new model takes.
    pub limit_tokens: u64,
    /// How it is known that it does not fit.
    pub evidence: ChoiceEvidenceCode,
    /// Where it stands.
    pub state: SummaryChoiceStateW,
}

impl Validate for ChoiceModelW {
    fn validate(&self) -> Result<(), Error> {
        text("provider_kind", &self.provider_kind, 1, MAX_NAME)?;
        text("model", &self.model, 1, MAX_MODEL)
    }
}

impl Validate for WriterOutlookW {
    fn validate(&self) -> Result<(), Error> {
        match self {
            Self::Unusable { model, .. } => {
                opt_text("outlook.model", model.as_deref(), 1, MAX_MODEL)
            }
            Self::Ready { .. } | Self::TooLong { .. } => Ok(()),
        }
    }
}

impl Validate for SummaryChoiceInfo {
    fn validate(&self) -> Result<(), Error> {
        self.old.validate()?;
        self.new.validate()?;
        match &self.state {
            SummaryChoiceStateW::Open { work: _, old, new } => {
                old.validate()?;
                new.validate()
            }
            SummaryChoiceStateW::Answered { .. } | SummaryChoiceStateW::Withdrawn { .. } => Ok(()),
        }
    }
}

no_bounds!(
    RespondSummaryChoice,
    SummaryChoiceResponded,
    ReadSummaryChoice
);

wire_body! {
    RespondSummaryChoice => RESPOND_SUMMARY_CHOICE,
    SummaryChoiceResponded => SUMMARY_CHOICE_RESPONDED,
    ReadSummaryChoice => READ_SUMMARY_CHOICE,
    SummaryChoiceInfo => SUMMARY_CHOICE_INFO,
}
