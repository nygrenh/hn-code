//! When the open question has to be read again.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{DeviceId, SummaryChoiceId};
use client_state::view::{
    Actor, ChoiceEnd, ChoiceQuestion, Fetch, IntentReply, MutationKind, Q, QueueView, ReadRequest,
    Remote, SessionView, SyncState, Target, WithdrawnReason,
};

use super::card::{ActionNews, choice_target};
use super::instead::goes_to_old;

/// Follows the question of the shown session. Each question is read once when it appears and
/// again after a reconnect, because where it is sent and what it costs is only true for now.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ChoiceWatch {
    seen: Option<Seen>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Seen {
    choice: SummaryChoiceId,
    live: bool,
    step: Step,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    /// To be read as soon as the session is live.
    Due,
    /// Asked for, and not yet visible as a read.
    Asked,
    Known,
}

/// A question that ended without this client.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EndedQuestion {
    /// What it was about.
    pub question: ChoiceQuestion,
    /// How it ended.
    pub end: ChoiceEnd,
}

impl ChoiceWatch {
    /// The read to send now, if any. `remote` looks up what was read before.
    pub fn next(
        &mut self,
        view: &SessionView,
        remote: impl Fn(&ReadRequest) -> Remote<Arc<IntentReply>>,
    ) -> Option<ReadRequest> {
        let choice = super::choice_open(view)?;
        let live = view.sync == SyncState::Live;
        let mut step = match self.seen.filter(|seen| seen.choice == choice) {
            Some(seen) if seen.live || !live => seen.step,
            Some(_) | None => Step::Due,
        };
        let read = ReadRequest::ReadSummaryChoice {
            session: view.session,
            choice,
        };
        let held = remote(&read);
        let empty = held.value.is_none() && held.fetch == Fetch::Idle;
        match step {
            Step::Asked if !empty => step = Step::Known,
            // Dropped from the cache since.
            Step::Known if empty => step = Step::Due,
            Step::Due | Step::Asked | Step::Known => {}
        }
        let due = live && step == Step::Due && held.fetch != Fetch::InFlight;
        if due {
            step = Step::Asked;
        }
        self.seen = Some(Seen { choice, live, step });
        due.then_some(read)
    }

    /// How the question that was shown ended, once, unless this client's own answer, removal or
    /// change already tells it. `own` is this device, `queue` holds the work that waited and
    /// `news` looks up this client's actions.
    pub fn ended<'a>(
        &mut self,
        view: &SessionView,
        own: Option<DeviceId>,
        queue: Option<&QueueView>,
        news: impl Fn(Target) -> ActionNews<'a>,
    ) -> Option<EndedQuestion> {
        let shown = view.choices.get(self.seen?.choice)?;
        let end = shown.ended?.end;
        self.seen = None;
        let question = &shown.question;
        let master = view.session.master();
        let answer = news(choice_target(view.session, question.id));
        let waited = news(Target::Queue(Q::new(master, question.item)));
        let changed = end == ChoiceEnd::Withdrawn(WithdrawnReason::ModelChanged)
            && goes_to_old(question, queue)
            && waited.of(MutationKind::SetQueueItemOptions).settles();
        let told = answer.of(MutationKind::RespondSummaryChoice).settles()
            || waited.of(MutationKind::CancelQueueItem).settles()
            || changed;
        let by_us = matches!(
            end,
            ChoiceEnd::Answered { by: Actor::Device(device), .. } if Some(device) == own
        );
        (!told && !by_us).then(|| EndedQuestion {
            question: question.clone(),
            end,
        })
    }

    /// Reads the question again, as after a change to a profile or a read that was not sent.
    pub const fn again(&mut self) {
        if let Some(seen) = &mut self.seen {
            seen.step = Step::Due;
        }
    }
}
