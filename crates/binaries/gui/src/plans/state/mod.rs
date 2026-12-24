//! Notes typed on plan cards.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::{HashMap, HashSet};

use client_state::re_exports::SessionId;
use client_state::view::{AttentionState, PlanStanding, Q};

use crate::model::Model;

use super::Key;

/// The notes of plans that were not accepted yet.
#[derive(Debug, Default)]
pub(crate) struct PlansUi {
    notes: HashMap<Key, String>,
    /// Sessions whose plan waits, for the session list.
    ready: HashSet<Q<SessionId>>,
}

impl PlansUi {
    pub(crate) fn note(&self, key: Key) -> &str {
        self.notes.get(&key).map_or("", String::as_str)
    }

    pub(super) fn set_note(&mut self, key: Key, note: String) {
        if note.is_empty() {
            self.notes.remove(&key);
        } else {
            self.notes.insert(key, note);
        }
    }

    /// Whether a plan of `session` waits for the user.
    pub(crate) fn is_ready(&self, session: Q<SessionId>) -> bool {
        self.ready.contains(&session)
    }

    /// Notes which sessions wait and forgets the notes of plans that were accepted or replaced.
    pub(crate) fn sync(&mut self, model: &Model) {
        let entries = model.attention.entries.iter();
        self.ready = entries
            .filter(|entry| matches!(entry.state, AttentionState::PlanReady { .. }))
            .map(|entry| entry.session)
            .collect();
        self.notes.retain(|(session, plan), _| {
            // A transcript that is not loaded says nothing about its plans.
            model.transcript(*session).is_none_or(|view| {
                view.plans.get(*plan).is_none()
                    || matches!(
                        view.plan_standing(*plan),
                        None | Some(PlanStanding::Proposed | PlanStanding::Rejected)
                    )
            })
        });
    }
}
