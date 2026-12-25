//! The question which model writes a summary, to wire DTOs.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use master_runtime::{SummaryChoiceReadout, SummaryCost, WriterReadout};
use protocol::{
    ChoiceEvidenceCode, ChoiceModelW, ChoiceWorkCode, ModelUnusableCode, PreconditionCurrent,
    SummaryChoiceInfo, SummaryChoiceStateW, SummaryCostW, SummaryForecastW, SummaryMethodCode,
    SummaryWriterCode, WithdrawnReasonCode, WriterOutlookW,
};
use session::{
    ChoiceEnd, ChoiceEvidence, ModelChoice, SummaryMethod, SummaryWriter, WithdrawnReason,
};
use session_runtime::{
    ChoiceState, ChoiceWork, ModelUnusable, SummaryChoiceResponded, WriterOutlook,
};
use work_queue::Actor;

use super::{queue_actor, replayed};

const fn writer(writer: SummaryWriter) -> SummaryWriterCode {
    match writer {
        SummaryWriter::Old => SummaryWriterCode::OLD,
        SummaryWriter::New => SummaryWriterCode::NEW,
    }
}

const fn withdrawn(reason: WithdrawnReason) -> WithdrawnReasonCode {
    match reason {
        WithdrawnReason::MessageGone => WithdrawnReasonCode::MESSAGE_GONE,
        WithdrawnReason::ModelChanged => WithdrawnReasonCode::MODEL_CHANGED,
        WithdrawnReason::ConversationChanged => WithdrawnReasonCode::CONVERSATION_CHANGED,
        WithdrawnReason::FitsNow => WithdrawnReasonCode::FITS_NOW,
    }
}

pub(crate) const fn summary_choice_responded(
    responded: SummaryChoiceResponded,
) -> protocol::SummaryChoiceResponded {
    protocol::SummaryChoiceResponded {
        choice_id: responded.choice,
        writer: writer(responded.writer),
        replayed: replayed(responded.replayed),
    }
}

/// Why a question takes no answer now, as the state the client has to show.
pub(crate) fn summary_choice_end(end: ChoiceEnd, by: Actor) -> PreconditionCurrent {
    match end {
        ChoiceEnd::Answered(chosen) => PreconditionCurrent::SummaryChoiceAnswered {
            writer: writer(chosen),
            by: queue_actor(by),
        },
        ChoiceEnd::Withdrawn(reason) => {
            PreconditionCurrent::SummaryChoiceWithdrawn(withdrawn(reason))
        }
    }
}

fn model(choice: ModelChoice) -> ChoiceModelW {
    ChoiceModelW {
        profile_id: choice.profile_id,
        provider_kind: choice.provider_kind.into_string(),
        model: choice.model.into_string(),
    }
}

fn outlook(readout: WriterReadout) -> WriterOutlookW {
    match readout.outlook {
        WriterOutlook::Ready { server, forecast } => WriterOutlookW::Ready {
            server,
            forecast: SummaryForecastW {
                method: match forecast.method {
                    SummaryMethod::Whole => SummaryMethodCode::WHOLE,
                    SummaryMethod::ToAnchor => SummaryMethodCode::TO_ANCHOR,
                    SummaryMethod::Transcript => SummaryMethodCode::TRANSCRIPT,
                },
                requests: forecast.requests,
                input_tokens: forecast.input_tokens,
                output_tokens: forecast.output_tokens,
                cost: match readout.cost {
                    SummaryCost::Unknown => SummaryCostW::Unknown,
                    SummaryCost::NoCharge => SummaryCostW::NoCharge,
                    SummaryCost::UpTo(cost) => SummaryCostW::UpTo(cost.as_pico()),
                },
            },
        },
        WriterOutlook::TooLong { server } => WriterOutlookW::TooLong { server },
        WriterOutlook::Unusable(reason) => {
            let (reason, model) = match reason {
                ModelUnusable::ProfileRemoved => (ModelUnusableCode::PROFILE_REMOVED, None),
                ModelUnusable::SecretMissing => (ModelUnusableCode::SECRET_MISSING, None),
                ModelUnusable::OtherModel { model } => {
                    (ModelUnusableCode::OTHER_MODEL, Some(model.into_string()))
                }
                ModelUnusable::InvalidProfile => (ModelUnusableCode::INVALID_PROFILE, None),
            };
            WriterOutlookW::Unusable { reason, model }
        }
    }
}

/// A question; one whose record is closed carries its end, and an open one both outlooks.
pub(crate) fn summary_choice_info(readout: SummaryChoiceReadout) -> SummaryChoiceInfo {
    let SummaryChoiceReadout { record, state } = readout;
    let state = match state {
        ChoiceState::Open(writers) => SummaryChoiceStateW::Open {
            work: match writers.work {
                ChoiceWork::Message => ChoiceWorkCode::MESSAGE,
                ChoiceWork::Summary => ChoiceWorkCode::SUMMARY,
            },
            old: outlook(writers.old),
            new: outlook(writers.new),
        },
        ChoiceState::Closed(resolution) => match resolution.end {
            ChoiceEnd::Answered(chosen) => SummaryChoiceStateW::Answered {
                writer: writer(chosen),
                by: queue_actor(resolution.by),
            },
            ChoiceEnd::Withdrawn(reason) => SummaryChoiceStateW::Withdrawn {
                reason: withdrawn(reason),
            },
        },
    };
    SummaryChoiceInfo {
        choice_id: record.choice_id,
        item_id: record.item_id,
        leaf_turn_id: record.question.leaf,
        old: model(record.question.old),
        new: model(record.question.new),
        conversation_tokens: record.size.conversation_tokens,
        limit_tokens: record.size.limit_tokens,
        evidence: match record.size.evidence {
            ChoiceEvidence::Estimated => ChoiceEvidenceCode::ESTIMATED,
            ChoiceEvidence::Refused => ChoiceEvidenceCode::REFUSED,
        },
        state,
    }
}
