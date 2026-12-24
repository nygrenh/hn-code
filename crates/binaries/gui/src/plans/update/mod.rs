//! Turns plan card events into `RespondPlan` intents.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{AttentionState, Intent, Mutation, PlanStanding, Q};
use iced::Task;

use crate::app::{App, Message};
use crate::approvals::clamp;

use super::{Key, MAX_NOTE, PlanMsg, note_id, target, waiting};

impl App {
    /// Applies a plan card event.
    pub(crate) fn plan_update(&mut self, msg: PlanMsg) -> Task<Message> {
        match msg {
            PlanMsg::Note(key, text) => self.plans.set_note(key, clamp(text, MAX_NOTE)),
            PlanMsg::Answer(key, leaf, choice) => {
                if !self.plan_open(key) {
                    return Task::none();
                }
                let (session, plan) = key;
                let answer = choice.answer(self.plans.note(key));
                let sent = self.submit(Intent::Mutate(Mutation::RespondPlan {
                    session,
                    plan,
                    expected_leaf: leaf,
                    answer,
                }));
                if sent {
                    // The buttons go away, so the keyboard returns to the message field.
                    return iced::widget::operation::focus(crate::conversation::INPUT_ID);
                }
            }
        }
        Task::none()
    }

    /// Whether `key` can be answered and no answer is on its way.
    fn plan_open(&self, key: Key) -> bool {
        self.model.pending_for(target(key)).is_none()
            && self.model.transcript(key.0).is_some_and(|view| {
                matches!(
                    view.plan_standing(key.1),
                    Some(PlanStanding::Proposed | PlanStanding::Rejected)
                )
            })
    }

    /// Whether a plan waits, in this session or on any master.
    pub(crate) fn has_plans(&self) -> bool {
        self.waiting_plan().is_some() || super::count(&self.model) > 0
    }

    /// The plan of the open session that waits.
    pub(crate) fn waiting_plan(&self) -> Option<Key> {
        let session = self.active?;
        let plan = waiting(self.model.transcript(session)?)?;
        let key = (session, plan.id);
        self.model.pending_for(target(key)).is_none().then_some(key)
    }

    /// Moves the keyboard to the note of the waiting plan, never to an answer.
    pub(crate) fn next_plan(&mut self) -> Task<Message> {
        if let Some(key) = self.waiting_plan() {
            self.scroll.jump_to_end();
            return crate::ui::focus_control(note_id(key));
        }
        let elsewhere = self.model.attention.entries.iter().find(|entry| {
            matches!(entry.state, AttentionState::PlanReady { .. })
                && Some(entry.session) != self.active
        });
        match elsewhere.map(|entry| entry.session) {
            Some(session) => self.update(Message::SelectSession(session)),
            None => Task::none(),
        }
    }
}
