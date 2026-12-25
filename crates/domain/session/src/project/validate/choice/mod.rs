//! The rules for the question which model writes a summary.
use crate::prelude::*;

use crate::{
    ChoiceEvidence, ContextSummaryStarted, SessionEvent as Event, SessionState, SummaryChoiceAsked,
    SummaryChoiceResolved, failure::violated,
};

/// A question is about the conversation up to a turn of the idle active branch, read from a root on
/// it, and two models, one of which read it last.
pub(super) fn check_asked(state: &SessionState, event: &SummaryChoiceAsked) -> Result<(), Error> {
    let choices = state.choices();
    if choices.pending().is_some() {
        return Err(violated(ValidationRule::ChoiceAlreadyOpen));
    }
    if choices.get(event.choice_id).is_some() {
        return Err(violated(ValidationRule::DuplicateChoice));
    }
    let tree = state.tree();
    let (question, size) = (&event.question, event.size);
    let placed = state.running().is_none()
        && state.open_summary().is_none()
        && tree
            .active_leaf()
            .is_some_and(|active| tree.is_ancestor(question.leaf, active))
        && question.base_root.is_none_or(|root| {
            tree.root(root)
                .is_some_and(|root| tree.is_ancestor(root.anchor.turn(), question.leaf))
        });
    let other = question.old != question.new
        && tree.last_reader(question.leaf).as_ref() == Some(&question.old);
    let over = size.limit_tokens > 0
        && size.conversation_tokens > 0
        && (size.evidence == ChoiceEvidence::Refused
            || size.conversation_tokens > size.limit_tokens);
    if placed && other && over {
        Ok(())
    } else {
        Err(violated(ValidationRule::ChoiceMismatch))
    }
}

/// Only the open question can end.
pub(super) fn check_resolved(
    state: &SessionState,
    event: &SummaryChoiceResolved,
) -> Result<(), Error> {
    let open = state.choices().pending();
    if open.is_none_or(|open| open.choice_id != event.choice_id) {
        return Err(violated(ValidationRule::ChoiceNotOpen));
    }
    Ok(())
}

/// A run that names an answer is on its conversation, and its writer is the one chosen.
pub(super) fn check_used(state: &SessionState, event: &ContextSummaryStarted) -> Result<(), Error> {
    let Some(choice) = event.choice_id else {
        return Ok(());
    };
    let fits = state.choices().get(choice).is_some_and(|record| {
        let question = &record.question;
        let at = event.place.turn();
        let on_line = state.tree().is_ancestor(question.leaf, at);
        let chosen = record.usable_answer().map(|writer| question.model(writer));
        on_line && chosen == Some(&event.writer)
    });
    if fits {
        Ok(())
    } else {
        Err(violated(ValidationRule::ChoiceMismatch))
    }
}

/// The conversation stays as it is while a question about it is open.
pub(super) fn check_left(state: &SessionState, event: &Event) -> Result<(), Error> {
    let moves = matches!(
        event,
        Event::TurnStarted(_)
            | Event::ActiveBranchSet(_)
            | Event::ContextRootSelected(_)
            | Event::ContextRootCreated(_)
            | Event::ContextSummaryStarted(_)
    );
    if moves && state.choices().pending().is_some() {
        return Err(violated(ValidationRule::ChoiceLeft));
    }
    Ok(())
}
