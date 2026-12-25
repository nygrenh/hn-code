//! The question which model writes a summary, as text and JSON.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_present::{ChoiceCard, ChoiceStep, choice_ask};
use client_state::view::{
    ChoiceEnd, ChoiceModelView, ChoiceQuestion, ChoiceStanding, ModelUnusable, SummaryChoiceView,
    SummaryCost, WriterOutlook,
};
use serde_json::{Value, json};

use super::actor;
use super::money::usd;

/// What stands under the title of `card`, one line each.
pub(crate) fn choice_text(card: &ChoiceCard, other: Option<&str>) -> Vec<String> {
    let mut lines = Vec::new();
    if !matches!(card.step, ChoiceStep::Ended(_)) {
        lines.extend(card.size());
    }
    if !card.answers().is_empty() {
        lines.push(choice_ask().to_owned());
        for answer in card.answers() {
            lines.push(format!("- {}", answer.label));
            lines.extend(answer.lines.iter().map(|line| format!("  {line}")));
        }
        lines.push(card.unsent().to_owned());
    }
    lines.extend(card.state(other));
    if let Some(problem) = &card.problem {
        lines.push(crate::error::sentences(problem));
    }
    lines
        .iter()
        .map(|line| tui_inline::sanitize(line))
        .collect()
}

/// A question as it was read, and what each answer means while it waits.
pub(crate) fn summary_choice(read: &SummaryChoiceView) -> Value {
    match &read.standing {
        ChoiceStanding::Open { old, new, .. } => record(&read.question, None, Some((old, new))),
        ChoiceStanding::Closed(end) => record(&read.question, Some(*end), None),
    }
}

/// A question from the session's history.
pub(crate) fn choice_record(question: &ChoiceQuestion, end: Option<ChoiceEnd>) -> Value {
    record(question, end, None)
}

fn record(
    question: &ChoiceQuestion,
    end: Option<ChoiceEnd>,
    writers: Option<(&WriterOutlook, &WriterOutlook)>,
) -> Value {
    let ChoiceQuestion {
        id,
        item,
        leaf,
        old,
        new,
        conversation_tokens,
        limit_tokens,
        evidence,
    } = question;
    let side = |model: &ChoiceModelView, now: Option<&WriterOutlook>| {
        json!({
            "profile": model.profile.to_string(),
            "provider": model.provider_kind,
            "model": model.model,
            "now": now.map(outlook),
        })
    };
    let (state, answer, by, reason) = match end {
        Some(ChoiceEnd::Answered { writer, by }) => {
            ("answered", Some(writer.wire_name()), Some(by), None)
        }
        Some(ChoiceEnd::Withdrawn(reason)) => ("withdrawn", None, None, Some(reason.wire_name())),
        None => ("waiting", None, None, None),
    };
    json!({
        "id": id.to_string(),
        "item": item.to_string(),
        "after_turn": leaf.to_string(),
        "state": state,
        "conversation_tokens": conversation_tokens,
        "limit_tokens": limit_tokens,
        "evidence": evidence.wire_name(),
        "old": side(old, writers.map(|(old, _)| old)),
        "new": side(new, writers.map(|(_, new)| new)),
        "answer": answer,
        "by": by.map(actor),
        "withdrawn_reason": reason,
    })
}

fn outlook(outlook: &WriterOutlook) -> Value {
    let unusable = |reason: &str, model: Option<&str>| json!({ "usable": false, "reason": reason, "model_now": model });
    match outlook {
        WriterOutlook::Ready { server, forecast } => json!({
            "usable": true,
            "server": server.as_str(),
            "method": forecast.method.wire_name(),
            "requests": forecast.requests,
            "input_tokens": forecast.input_tokens,
            "output_tokens": forecast.output_tokens,
            "charge": match forecast.cost {
                SummaryCost::Unknown => "unknown",
                SummaryCost::NoCharge => "none",
                SummaryCost::UpTo(_) => "up_to",
            },
            "max_cost_usd": match forecast.cost {
                SummaryCost::UpTo(cost) => Some(usd(cost)),
                SummaryCost::Unknown | SummaryCost::NoCharge => None,
            },
        }),
        WriterOutlook::TooLong { server } => json!({
            "usable": false,
            "reason": "too_long",
            "server": server.as_str(),
        }),
        WriterOutlook::Unusable(why) => match why {
            ModelUnusable::ProfileRemoved => unusable("profile_removed", None),
            ModelUnusable::SecretMissing => unusable("secret_missing", None),
            ModelUnusable::OtherModel(model) => unusable("other_model", Some(model)),
            ModelUnusable::InvalidProfile => unusable("invalid_profile", None),
        },
    }
}
