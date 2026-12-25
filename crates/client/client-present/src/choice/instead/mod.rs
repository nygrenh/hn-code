//! The previous model answers the waiting message itself, so nothing is summarised.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::re_exports::{ProfileId, SessionId};
use client_state::view::{ChoiceQuestion, Mutation, Q, QueueView, TurnOverrides, WorkItemView};

/// Whether the waiting message of `question` goes to the previous model by now, so that the
/// question is about to end.
pub(super) fn goes_to_old(question: &ChoiceQuestion, queue: Option<&QueueView>) -> bool {
    let row = queue.and_then(|queue| queue.row(question.item));
    let chosen = row.and_then(|row| row.item.overrides?.profile);
    chosen == Some(question.old.profile) && question.old.profile != question.new.profile
}

/// Has `profile` answer the queued `message` and keeps what else was set for it.
pub fn use_profile(session: Q<SessionId>, message: &WorkItemView, profile: ProfileId) -> Mutation {
    Mutation::SetQueueItemOptions {
        session,
        item: *message.id.id(),
        expected_revision: message.revision,
        delivery: None,
        overrides: Some(TurnOverrides {
            profile: Some(profile),
            ..message.overrides.unwrap_or_default()
        }),
    }
}

/// The previous model gets the message, and no summary is written.
pub fn old_model_answers(question: &ChoiceQuestion) -> String {
    format!("{} answers this message", question.old.model)
}
