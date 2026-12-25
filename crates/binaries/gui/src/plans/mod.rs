//! Proposed plans: the card that asks, the lines plans leave behind and the answers.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::PlanChoice;
use client_state::re_exports::{MasterId, SessionId, TurnId};
use client_state::view::{Actor, AttentionState, Q, Target};
use id_base::PlanId;

use crate::model::Model;

pub(crate) use card::{PlanCx, answer_id, card};
pub(crate) use client_present::plan_waiting as waiting;
pub(crate) use row::{under_turn, work};
pub(crate) use state::PlansUi;

mod card;
mod row;
mod state;
mod update;

/// One plan of one session.
pub(crate) type Key = (Q<SessionId>, PlanId);

/// Notes are cut to this many bytes, the master's bound.
pub(crate) const MAX_NOTE: usize = 24 * 1024;

/// Plan card events.
#[derive(Clone, Debug)]
pub(crate) enum PlanMsg {
    /// Edits the note.
    Note(Key, String),
    /// Answers as the user saw it, with this turn last.
    Answer(Key, TurnId, PlanChoice),
}

pub(crate) fn target((session, plan): Key) -> Target {
    Target::Plan(Q::new(session.master(), plan))
}

/// Names the note field, where the keyboard starts on a card.
pub(crate) fn note_id((session, plan): Key) -> String {
    format!("plan-note:{}:{}:{plan}", session.master(), session.id())
}

/// The name of the device that acted, when it is not this one.
pub(crate) fn other_device(model: &Model, master: MasterId, by: Option<Actor>) -> Option<String> {
    match by? {
        Actor::Device(device) if model.own_device(master) != Some(device) => {
            Some(model.device_label(master, device))
        }
        Actor::Device(_) | Actor::Master => None,
    }
}

/// Plans that wait on any master.
pub(crate) fn count(model: &Model) -> usize {
    let entries = model.attention.entries.iter();
    entries
        .filter(|entry| matches!(entry.state, AttentionState::PlanReady { .. }))
        .count()
}
