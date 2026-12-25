//! Sends answers, reads the question and tells how it ended.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_present::Wording;
use client_state::re_exports::SessionId;
use client_state::view::{AttentionState, ChoiceEnd, Intent, Mutation, Q, ReadRequest};

use crate::app::{App, Event};
use crate::model::Model;

use super::{ChoiceMsg, news, waiting};

impl App {
    /// Applies a card event.
    pub(crate) fn choice_update(&mut self, message: ChoiceMsg) {
        let shown = waiting(self);
        match message {
            ChoiceMsg::Answer(session, choice, writer) => {
                // The card may have changed since it was drawn.
                let open = shown.filter(|card| Some(session) == self.active && card.id == choice);
                if open.is_some_and(|card| card.usable(writer).is_some()) {
                    self.submit(Intent::Mutate(Mutation::RespondSummaryChoice {
                        session,
                        choice,
                        writer,
                    }));
                }
            }
            ChoiceMsg::UseOldModel(session, item, profile) => {
                let open = shown.filter(|_| Some(session) == self.active);
                let offered = open.is_some_and(|card| {
                    let asked = card.question.as_ref().map(|question| question.item);
                    let old = card.old_model_instead().map(|(profile, _)| profile);
                    (asked, old) == (Some(item), Some(profile))
                });
                let queue = self.model.queue(session).filter(|_| offered);
                if let Some(row) = queue.and_then(|queue| queue.row(item)) {
                    let change = client_present::use_profile(session, &row.item, profile);
                    self.submit(Intent::Mutate(change));
                }
            }
            ChoiceMsg::Remove(session, item) => {
                let open = shown.filter(|card| Some(session) == self.active && card.removable());
                let asked = open.and_then(|card| card.question);
                if asked.is_some_and(|question| question.item == item) {
                    self.submit(Intent::Mutate(Mutation::CancelQueueItem {
                        session,
                        item,
                        expected_revision: None,
                    }));
                }
            }
            ChoiceMsg::Reread => {
                self.choice.again();
                self.choice_follow();
            }
        }
    }

    /// Follows the question of the open session after a snapshot that replaced `previous`.
    pub(crate) fn choice_sync(&mut self, previous: &Model) {
        if let Some(session) = self.active {
            let read = ReadRequest::ListProfiles(session.master());
            // A new key or address changes what an answer means.
            if self.model.remote(&read).value != previous.remote(&read).value {
                self.choice.again();
            }
        }
        self.choice_follow();
    }

    /// Reads the question when that is due, and tells an end that came from elsewhere.
    pub(crate) fn choice_follow(&mut self) {
        let model = Arc::clone(&self.model);
        let Some(view) = self.active.and_then(|session| model.transcript(session)) else {
            return;
        };
        let master = view.session.master();
        let own = model.own_device(master);
        let news = |target| news(&model, target);
        if let Some(ended) = self
            .choice
            .ended(view, own, model.queue(view.session), news)
        {
            let by = match ended.end {
                ChoiceEnd::Answered { by, .. } => Some(by),
                ChoiceEnd::Withdrawn(_) => None,
            };
            let other = crate::plans::other_device(&model, master, by);
            let question = Some(&ended.question);
            let text = client_present::choice_ended(ended.end, question, other.as_deref());
            let wording = Wording {
                headline: text.into(),
                detail: None,
                next: None,
            };
            self.report(Event::ChoiceEnded(view.session, wording));
        }
        let Some(sink) = self.sink.clone() else {
            return;
        };
        if let Some(read) = self.choice.next(view, |read| model.remote(read)) {
            if sink.submit(Intent::Read(read)).is_err() {
                self.choice.again();
            }
            // Names the device that answers first; without it the text says "another device".
            let devices = Intent::Read(ReadRequest::ListDevices(master));
            match sink.submit(devices) {
                Ok(_) | Err(_) => {}
            }
        }
    }

    /// Another session whose question waits.
    pub(crate) fn choice_elsewhere(&self) -> Option<Q<SessionId>> {
        let mut entries = self.model.attention.entries.iter();
        let waits = entries.find(|entry| {
            matches!(entry.state, AttentionState::AwaitingChoice { .. })
                && Some(entry.session) != self.active
        });
        waits.map(|entry| entry.session)
    }
}
