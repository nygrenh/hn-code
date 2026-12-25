//! Summary choice kinds: which model writes a summary was asked, and answered or withdrawn.
use crate::prelude::*;

use event_records as records;
use id_base::{ItemId, SummaryChoiceId};

use crate::{
    ChoiceEnd, ChoiceQuestion, ChoiceSize, ModelChoice, SummaryWriter,
    convert::{
        evidence_from_record, evidence_to_record, withdrawn_from_record, withdrawn_to_record,
    },
    event::empty_ext,
};

/// A user has to choose which model writes a summary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SummaryChoiceAsked {
    /// The question's id.
    pub choice_id: SummaryChoiceId,
    /// The queued item that waits.
    pub item_id: ItemId,
    /// What it is about.
    pub question: ChoiceQuestion,
    /// By how much the conversation does not fit.
    pub size: ChoiceSize,
}

impl TryFrom<records::SummaryChoiceAsked> for SummaryChoiceAsked {
    type Error = Error;

    fn try_from(body: records::SummaryChoiceAsked) -> Result<Self, Error> {
        Ok(Self {
            choice_id: body.choice_id,
            item_id: body.item_id,
            question: ChoiceQuestion {
                leaf: body.leaf_turn_id,
                base_root: body.base_root_id,
                old: model_from_record(body.old),
                new: model_from_record(body.new),
            },
            size: ChoiceSize {
                conversation_tokens: body.conversation_tokens,
                limit_tokens: body.limit_tokens,
                evidence: evidence_from_record(body.evidence)?,
            },
        })
    }
}

impl TryFrom<SummaryChoiceAsked> for records::SummaryChoiceAsked {
    type Error = Error;

    fn try_from(event: SummaryChoiceAsked) -> Result<Self, Error> {
        let SummaryChoiceAsked { question, size, .. } = event;
        Ok(Self {
            choice_id: event.choice_id,
            item_id: event.item_id,
            leaf_turn_id: question.leaf,
            base_root_id: question.base_root,
            old: model_to_record(question.old),
            new: model_to_record(question.new),
            conversation_tokens: size.conversation_tokens,
            limit_tokens: size.limit_tokens,
            evidence: evidence_to_record(size.evidence),
            ext: empty_ext(),
        })
    }
}

/// The question was answered, or no longer matters. The record's actor did it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SummaryChoiceResolved {
    /// The question.
    pub choice_id: SummaryChoiceId,
    /// How it ended.
    pub end: ChoiceEnd,
}

impl TryFrom<records::SummaryChoiceResolved> for SummaryChoiceResolved {
    type Error = Error;

    fn try_from(body: records::SummaryChoiceResolved) -> Result<Self, Error> {
        Ok(Self {
            choice_id: body.choice_id,
            end: match body.outcome {
                records::ChoiceOutcome::Old => ChoiceEnd::Answered(SummaryWriter::Old),
                records::ChoiceOutcome::New => ChoiceEnd::Answered(SummaryWriter::New),
                records::ChoiceOutcome::Withdrawn(reason) => {
                    ChoiceEnd::Withdrawn(withdrawn_from_record(reason)?)
                }
            },
        })
    }
}

impl TryFrom<SummaryChoiceResolved> for records::SummaryChoiceResolved {
    type Error = Error;

    fn try_from(event: SummaryChoiceResolved) -> Result<Self, Error> {
        Ok(Self {
            choice_id: event.choice_id,
            outcome: match event.end {
                ChoiceEnd::Answered(SummaryWriter::Old) => records::ChoiceOutcome::Old,
                ChoiceEnd::Answered(SummaryWriter::New) => records::ChoiceOutcome::New,
                ChoiceEnd::Withdrawn(reason) => {
                    records::ChoiceOutcome::Withdrawn(withdrawn_to_record(reason))
                }
            },
            ext: empty_ext(),
        })
    }
}

fn model_from_record(model: records::ChoiceModel) -> ModelChoice {
    ModelChoice {
        profile_id: model.profile_id,
        provider_kind: model.provider_kind,
        model: model.model,
    }
}

fn model_to_record(model: ModelChoice) -> records::ChoiceModel {
    records::ChoiceModel {
        profile_id: model.profile_id,
        provider_kind: model.provider_kind,
        model: model.model,
    }
}
