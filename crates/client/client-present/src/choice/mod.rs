//! What clients say about the question which model writes a summary.
use crate::prelude::*;

use client_state::re_exports::SummaryChoiceId;
use client_state::view::{
    ChoiceEnd, ChoiceQuestion, SessionView, SummaryWriter, SyncState, WithdrawnReason,
};

pub use card::{
    ActionNews, ChoiceAnswer, ChoiceCard, ChoiceStep, choice_answer, choice_ask, choice_card,
    choice_reread, choice_size, choice_taken, choice_target,
};
pub use instead::{old_model_answers, use_profile};
pub use watch::{ChoiceWatch, EndedQuestion};

mod card;
mod instead;
mod watch;

/// The question that waits for an answer now.
pub fn choice_open(view: &SessionView) -> Option<SummaryChoiceId> {
    let ended = |id| {
        view.choices
            .get(id)
            .is_some_and(|choice| choice.ended.is_some())
    };
    // The status may be ahead of the events, or behind them.
    if let Some(waiting) = view.choices.waiting.filter(|id| !ended(*id)) {
        return Some(waiting);
    }
    // While old events still arrive, a question may look open that ended long ago.
    let replaying = view.sync == SyncState::CatchingUp
        && (view.ahead.is_some() || view.head_seq < view.server_head_seq);
    let open = view.choices.open().filter(|_| !replaying)?;
    Some(open.question.id)
}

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
    let headline = choice_ended(end, question, other).into();
    let detail = match end {
        ChoiceEnd::Answered { .. } => "That answer counts. Yours changed nothing.",
        ChoiceEnd::Withdrawn(_) => "Your answer changed nothing.",
    };
    Wording {
        headline,
        detail: Some(detail.into()),
        next: None,
    }
}

/// How a question ended without this client. Takes what [`choice_closed`] does.
pub fn choice_ended(
    end: ChoiceEnd,
    question: Option<&ChoiceQuestion>,
    other: Option<&str>,
) -> String {
    let reason = match end {
        ChoiceEnd::Answered { writer, .. } => {
            let on = other.map_or_else(String::new, |device| format!(" on {device}"));
            let who = question.and_then(|question| question.model(writer));
            let who = match (who, writer) {
                (Some(model), _) => model.model.as_str(),
                (None, SummaryWriter::Old) => "the previous model",
                (None, SummaryWriter::New) => "the new model",
                (None, SummaryWriter::Unknown(_)) => "another model",
            };
            return format!("Already answered{on}: {who} writes the summary");
        }
        ChoiceEnd::Withdrawn(reason) => reason,
    };
    String::from(match reason {
        WithdrawnReason::MessageGone => "The request that needed this answer is gone",
        WithdrawnReason::ModelChanged => "The conversation goes to another model now",
        WithdrawnReason::ConversationChanged => {
            "The conversation has changed since the question was asked"
        }
        WithdrawnReason::FitsNow => "The conversation fits the new model now",
        WithdrawnReason::Unknown(_) => "The question no longer applies",
    })
}
