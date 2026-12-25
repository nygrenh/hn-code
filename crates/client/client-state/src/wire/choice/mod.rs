//! The question which model writes a summary, from wire DTOs and records.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use protocol::{
    ChoiceModelW, ModelUnusableCode, SummaryChoiceInfo, SummaryChoiceResponded,
    SummaryChoiceStateW, SummaryCostW, SummaryWriterCode, WireActor, WithdrawnReasonCode,
    WriterOutlookW,
};

use super::inbound::actor;
use crate::view::{
    ChoiceEnd, ChoiceEvidence, ChoiceModelView, ChoiceQuestion, ChoiceRespondedView,
    ChoiceStanding, ChoiceWork, CostView, ModelUnusable, SummaryChoiceView, SummaryCost,
    SummaryForecast, SummaryMethod, SummaryWriter, WithdrawnReason, WriterOutlook,
};

pub(crate) fn recorded_model(model: event_records::ChoiceModel) -> ChoiceModelView {
    ChoiceModelView {
        profile: model.profile_id,
        provider_kind: model.provider_kind.into_string(),
        model: model.model.into_string(),
    }
}

fn choice_model(model: ChoiceModelW) -> ChoiceModelView {
    ChoiceModelView {
        profile: model.profile_id,
        provider_kind: model.provider_kind,
        model: model.model,
    }
}

pub(crate) const fn answered(writer: SummaryWriterCode, by: WireActor) -> ChoiceEnd {
    ChoiceEnd::Answered {
        writer: SummaryWriter::from_code(writer.get()),
        by: actor(by),
    }
}

pub(crate) const fn withdrawn(reason: WithdrawnReasonCode) -> ChoiceEnd {
    ChoiceEnd::Withdrawn(WithdrawnReason::from_code(reason.get()))
}

fn outlook(outlook: WriterOutlookW) -> WriterOutlook {
    match outlook {
        WriterOutlookW::Ready { server, forecast } => WriterOutlook::Ready {
            server,
            forecast: SummaryForecast {
                method: SummaryMethod::from_code(forecast.method.get()),
                requests: forecast.requests,
                input_tokens: forecast.input_tokens,
                output_tokens: forecast.output_tokens,
                cost: match forecast.cost {
                    SummaryCostW::Unknown => SummaryCost::Unknown,
                    SummaryCostW::NoCharge => SummaryCost::NoCharge,
                    SummaryCostW::UpTo(pico) => SummaryCost::UpTo(CostView::from_pico(pico)),
                },
            },
        },
        WriterOutlookW::TooLong { server } => WriterOutlook::TooLong { server },
        WriterOutlookW::Unusable { reason, model } => {
            WriterOutlook::Unusable(match (reason, model) {
                (ModelUnusableCode::PROFILE_REMOVED, _) => ModelUnusable::ProfileRemoved,
                (ModelUnusableCode::SECRET_MISSING, _) => ModelUnusable::SecretMissing,
                (ModelUnusableCode::OTHER_MODEL, Some(model)) => ModelUnusable::OtherModel(model),
                _ => ModelUnusable::InvalidProfile,
            })
        }
    }
}

pub(crate) fn summary_choice(info: SummaryChoiceInfo) -> SummaryChoiceView {
    SummaryChoiceView {
        question: ChoiceQuestion {
            id: info.choice_id,
            item: info.item_id,
            leaf: info.leaf_turn_id,
            old: choice_model(info.old),
            new: choice_model(info.new),
            conversation_tokens: info.conversation_tokens,
            limit_tokens: info.limit_tokens,
            evidence: ChoiceEvidence::from_code(info.evidence.get()),
        },
        standing: match info.state {
            SummaryChoiceStateW::Open { work, old, new } => ChoiceStanding::Open {
                work: ChoiceWork::from_code(work.get()),
                old: outlook(old),
                new: outlook(new),
            },
            SummaryChoiceStateW::Answered { writer, by } => {
                ChoiceStanding::Closed(answered(writer, by))
            }
            SummaryChoiceStateW::Withdrawn { reason } => ChoiceStanding::Closed(withdrawn(reason)),
        },
    }
}

pub(crate) const fn choice_responded(body: &SummaryChoiceResponded) -> ChoiceRespondedView {
    ChoiceRespondedView {
        choice: body.choice_id,
        writer: SummaryWriter::from_code(body.writer.get()),
    }
}
