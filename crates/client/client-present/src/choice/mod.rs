//! What clients say about the question which model writes a summary.
use crate::prelude::*;

use client_state::view::{ChoiceEnd, ChoiceQuestion, SummaryWriter, WithdrawnReason};

/// The state of a session whose summary waits for an answer.
pub const fn choice_waiting() -> &'static str {
    "Waiting for your choice"
}

/// Why a summary has to be written first.
pub fn choice_reason(new_model: &str) -> String {
    format!("This conversation does not fit {new_model}")
}

/// Why an answer was not taken. `question` names the models when it is known, and `other` the
/// device that answered, when it is not this one.
pub fn choice_closed(
    end: ChoiceEnd,
    question: Option<&ChoiceQuestion>,
    other: Option<&str>,
) -> Wording {
    match end {
        ChoiceEnd::Answered { writer, .. } => {
            let on = other.map_or_else(String::new, |device| format!(" on {device}"));
            let who = question.and_then(|question| question.model(writer));
            let who = match (who, writer) {
                (Some(model), _) => model.model.as_str(),
                (None, SummaryWriter::Old) => "the previous model",
                (None, SummaryWriter::New) => "the new model",
                (None, SummaryWriter::Unknown(_)) => "another model",
            };
            Wording {
                headline: format!("Already answered{on}: {who} writes the summary").into(),
                detail: Some("That answer counts. Yours changed nothing.".into()),
                next: None,
            }
        }
        ChoiceEnd::Withdrawn(reason) => Wording::label(match reason {
            WithdrawnReason::MessageGone => "The request that needed this answer is gone",
            WithdrawnReason::ModelChanged => "The conversation goes to another model now",
            WithdrawnReason::ConversationChanged => {
                "The conversation has changed since the question was asked"
            }
            WithdrawnReason::FitsNow => "The conversation fits the new model now",
            WithdrawnReason::Unknown(_) => "The question no longer applies",
        })
        .with_detail("Your answer changed nothing."),
    }
}
