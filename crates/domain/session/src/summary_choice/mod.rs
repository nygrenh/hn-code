//! The question which model writes a summary that the next model needs but could not read whole.
use crate::prelude::*;

use std::{collections::BTreeMap, sync::Arc};

use event_records::EventSeq;
use id_base::{ContextRootId, ItemId, SummaryChoiceId, TurnId};
use work_queue::Actor;

use crate::{ModelChoice, TurnTree};

text_enum!(
    /// `summary_choices.evidence`: how it is known that the conversation does not fit.
    ChoiceEvidence, "evidence" {
        /// By estimate.
        Estimated = "estimated",
        /// The new model refused a request of this conversation for its size.
        Refused = "refused",
    }
);

text_enum!(
    /// `summary_choices.withdrawn_reason`: why a question ended without an answer.
    WithdrawnReason, "withdrawn_reason" {
        /// The item that waited was removed or ended.
        MessageGone = "message_gone",
        /// The conversation goes to another model now.
        ModelChanged = "model_changed",
        /// The conversation reads something else now.
        ConversationChanged = "conversation_changed",
        /// The new model can read the conversation now.
        FitsNow = "fits_now",
    }
);

/// Who writes the summary.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SummaryWriter {
    /// The model that read the conversation so far.
    Old,
    /// The model the conversation goes to.
    New,
}

/// What a question is about. The message that waits is not part of it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChoiceQuestion {
    /// The end of the conversation.
    pub leaf: TurnId,
    /// What requests after it start from.
    pub base_root: Option<ContextRootId>,
    /// The model that read the conversation so far.
    pub old: ModelChoice,
    /// The model it goes to next.
    pub new: ModelChoice,
}

impl ChoiceQuestion {
    /// Returns the model `writer` stands for.
    pub const fn model(&self, writer: SummaryWriter) -> &ModelChoice {
        match writer {
            SummaryWriter::Old => &self.old,
            SummaryWriter::New => &self.new,
        }
    }
}

/// By how much the conversation does not fit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChoiceSize {
    /// Estimated tokens of the conversation.
    pub conversation_tokens: u64,
    /// The most input tokens the new model takes.
    pub limit_tokens: u64,
    /// How that is known.
    pub evidence: ChoiceEvidence,
}

/// How a question ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChoiceEnd {
    /// A person chose.
    Answered(SummaryWriter),
    /// Nobody answered, and it no longer matters.
    Withdrawn(WithdrawnReason),
}

/// The end of a question, with who caused it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChoiceResolution {
    /// How it ended.
    pub end: ChoiceEnd,
    /// Who answered, or whose action withdrew it.
    pub by: Actor,
    /// The event.
    pub seq: EventSeq,
}

/// One `summary_choices` row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SummaryChoiceRecord {
    /// The question's id.
    pub choice_id: SummaryChoiceId,
    /// The queued item that made it necessary.
    pub item_id: ItemId,
    /// What it is about.
    pub question: ChoiceQuestion,
    /// By how much the conversation does not fit.
    pub size: ChoiceSize,
    /// The event.
    pub asked_seq: EventSeq,
    /// How it ended; `None` while it waits for an answer.
    pub resolution: Option<ChoiceResolution>,
    /// A run used the answer and ended for good, so it counts no longer.
    pub spent: bool,
}

impl SummaryChoiceRecord {
    /// Returns the answer while it may still be used.
    pub fn usable_answer(&self) -> Option<SummaryWriter> {
        match self.resolution?.end {
            ChoiceEnd::Answered(writer) if !self.spent => Some(writer),
            ChoiceEnd::Answered(_) | ChoiceEnd::Withdrawn(_) => None,
        }
    }
}

/// Every question of a session. Clones share the records.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SummaryChoices {
    records: Arc<BTreeMap<SummaryChoiceId, SummaryChoiceRecord>>,
    pending: Option<SummaryChoiceId>,
}

impl SummaryChoices {
    /// Returns one question.
    pub fn get(&self, choice: SummaryChoiceId) -> Option<&SummaryChoiceRecord> {
        self.records.get(&choice)
    }

    /// Returns the question that waits for an answer.
    pub fn pending(&self) -> Option<&SummaryChoiceRecord> {
        self.get(self.pending?)
    }

    /// Returns the answer that holds for `question`. The newest question on its way through
    /// `tree` decides, also when turns that no model answered came after it.
    pub fn answer(
        &self,
        question: &ChoiceQuestion,
        tree: &TurnTree,
    ) -> Option<(SummaryChoiceId, SummaryWriter)> {
        let same = |asked: &ChoiceQuestion| {
            let ChoiceQuestion {
                leaf: _,
                base_root,
                old,
                new,
            } = asked;
            (base_root, old, new) == (&question.base_root, &question.old, &question.new)
        };
        let newest = self
            .records
            .values()
            .filter(|record| tree.is_ancestor(record.question.leaf, question.leaf))
            .max_by_key(|record| record.asked_seq)
            .filter(|record| same(&record.question))?;
        newest
            .usable_answer()
            .map(|writer| (newest.choice_id, writer))
    }

    pub(crate) fn insert(&mut self, record: SummaryChoiceRecord) {
        if record.resolution.is_none() {
            self.pending = Some(record.choice_id);
        }
        Arc::make_mut(&mut self.records).insert(record.choice_id, record);
    }

    pub(crate) fn resolve(&mut self, choice: SummaryChoiceId, resolution: ChoiceResolution) {
        if let Some(record) = Arc::make_mut(&mut self.records).get_mut(&choice) {
            record.resolution = Some(resolution);
        }
        self.pending = self.pending.filter(|pending| *pending != choice);
    }

    pub(crate) fn spend(&mut self, choice: SummaryChoiceId) {
        if let Some(record) = Arc::make_mut(&mut self.records).get_mut(&choice) {
            record.spent = true;
        }
    }
}
