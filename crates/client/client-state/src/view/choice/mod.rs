//! The question which model writes a summary that the next model could not read whole.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use id_base::{ItemId, ProfileId, ServerAddress, SummaryChoiceId, TurnId};
use time_base::Timestamp;

use super::codes::{ChoiceEvidence, ChoiceWork, SummaryMethod, SummaryWriter, WithdrawnReason};
use super::money::CostView;
use super::session::Actor;

/// One of the two models of a question, as it was when it was asked.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChoiceModelView {
    /// The profile.
    pub profile: ProfileId,
    /// Its provider kind.
    pub provider_kind: String,
    /// The model.
    pub model: String,
}

/// What a question is about. Nothing is sent to a model until it is answered.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChoiceQuestion {
    /// The question.
    pub id: SummaryChoiceId,
    /// The queued item that waits.
    pub item: ItemId,
    /// The end of the conversation.
    pub leaf: TurnId,
    /// The model that read the conversation last.
    pub old: ChoiceModelView,
    /// The model it does not fit.
    pub new: ChoiceModelView,
    /// Estimated tokens of the conversation.
    pub conversation_tokens: u64,
    /// The most input tokens the new model takes.
    pub limit_tokens: u64,
    /// How it is known that it does not fit.
    pub evidence: ChoiceEvidence,
}

impl ChoiceQuestion {
    /// The model `writer` stands for; `None` for an answer this build does not know.
    pub const fn model(&self, writer: SummaryWriter) -> Option<&ChoiceModelView> {
        match writer {
            SummaryWriter::Old => Some(&self.old),
            SummaryWriter::New => Some(&self.new),
            SummaryWriter::Unknown(_) => None,
        }
    }
}

/// How a question ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChoiceEnd {
    /// Somebody chose; the first answer holds.
    Answered {
        /// The answer.
        writer: SummaryWriter,
        /// Who chose.
        by: Actor,
    },
    /// Nobody answered, and it no longer matters.
    Withdrawn(WithdrawnReason),
}

/// A question from the session's history.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChoiceView {
    /// What it is about.
    pub question: ChoiceQuestion,
    /// When it was asked.
    pub asked_at: Timestamp,
    /// How it ended; `None` while it waits for an answer.
    pub ended: Option<EndedChoice>,
}

/// The end of a question and its time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EndedChoice {
    /// How.
    pub end: ChoiceEnd,
    /// When.
    pub at: Timestamp,
}

/// Every question of a session, in the order they were asked.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ChoicesView {
    /// The questions, at most the last of which is open.
    pub all: Vec<Arc<ChoiceView>>,
    /// The question the master last said waits. Its event may still be on the way;
    /// [`super::ReadRequest::ReadSummaryChoice`] reads it at once.
    pub waiting: Option<SummaryChoiceId>,
}

impl ChoicesView {
    /// The question with `id`.
    pub fn get(&self, id: SummaryChoiceId) -> Option<&ChoiceView> {
        let mut all = self.all.iter().rev();
        all.find(|choice| choice.question.id == id).map(Arc::as_ref)
    }

    /// The question that waits for an answer, once its event arrived.
    pub fn open(&self) -> Option<&ChoiceView> {
        let last = self.all.last().map(Arc::as_ref);
        last.filter(|choice| choice.ended.is_none())
    }
}

/// What a summary by one model would take. Estimates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SummaryForecast {
    /// How much of the conversation the model is given.
    pub method: SummaryMethod,
    /// Requests to the model.
    pub requests: u16,
    /// Input tokens of all of them.
    pub input_tokens: u64,
    /// Most output tokens of all of them.
    pub output_tokens: u64,
    /// What the provider charges.
    pub cost: SummaryCost,
}

/// What the provider charges for a summary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SummaryCost {
    /// No price is known.
    Unknown,
    /// Nothing: the model runs on the master's own machine or network.
    NoCharge,
    /// At most this, with nothing cached.
    UpTo(CostView),
}

/// Why a model cannot be used now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ModelUnusable {
    /// Its profile was removed.
    ProfileRemoved,
    /// Its API key is missing.
    SecretMissing,
    /// Its profile names another model now.
    OtherModel(String),
    /// Its profile's settings do not work, or a reason this build does not know.
    InvalidProfile,
}

/// Whether a model can write the summary now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WriterOutlook {
    /// It can.
    Ready {
        /// Where the conversation is sent.
        server: ServerAddress,
        /// What that takes.
        forecast: SummaryForecast,
    },
    /// The conversation is too long for it, even in parts.
    TooLong {
        /// Its server.
        server: ServerAddress,
    },
    /// It cannot be used.
    Unusable(ModelUnusable),
}

/// Where a question stands.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ChoiceStanding {
    /// It waits for an answer.
    Open {
        /// What goes on after the answer.
        work: ChoiceWork,
        /// What the answer [`SummaryWriter::Old`] means.
        old: WriterOutlook,
        /// What the answer [`SummaryWriter::New`] means.
        new: WriterOutlook,
    },
    /// It ended.
    Closed(ChoiceEnd),
}

/// A question as the master sees it now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SummaryChoiceView {
    /// What it is about.
    pub question: ChoiceQuestion,
    /// Where it stands.
    pub standing: ChoiceStanding,
}

/// The master took this client's answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChoiceRespondedView {
    /// The question.
    pub choice: SummaryChoiceId,
    /// What was recorded.
    pub writer: SummaryWriter,
}
