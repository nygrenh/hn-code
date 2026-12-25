//! The question which model writes a summary: its card, the answers and its end.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::{ActionNews, ChoiceCard};
use client_state::re_exports::{ItemId, ProfileId, SessionId, SummaryChoiceId};
use client_state::view::{AttentionState, Q, SummaryWriter, Target};

use crate::app::App;
use crate::model::Model;

pub(crate) use card::card;

mod card;
mod update;

/// Card events. Each names what it is about, so a click never reaches a newer question.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ChoiceMsg {
    /// Chooses who writes.
    Answer(Q<SessionId>, SummaryChoiceId, SummaryWriter),
    /// Has this profile answer the waiting message, which then needs no summary.
    UseOldModel(Q<SessionId>, ItemId, ProfileId),
    /// Takes the waiting request back.
    Remove(Q<SessionId>, ItemId),
    /// Reads again what each answer means.
    Reread,
}

/// This window's newest action on `target`.
fn news(model: &Model, target: Target) -> ActionNews<'_> {
    ActionNews {
        pending: model.pending_for(target),
        outcome: model.outcome_for(target),
    }
}

/// The question that waits in the open session.
pub(crate) fn waiting(app: &App) -> Option<ChoiceCard> {
    let view = app.model.transcript(app.active?)?;
    client_present::choice_card(
        view,
        app.model.queue(view.session),
        |read| app.model.remote(read),
        |target| news(&app.model, target),
    )
}

/// Questions that wait on any master.
pub(crate) fn count(model: &Model) -> usize {
    let entries = model.attention.entries.iter();
    entries
        .filter(|entry| matches!(entry.state, AttentionState::AwaitingChoice { .. }))
        .count()
}
