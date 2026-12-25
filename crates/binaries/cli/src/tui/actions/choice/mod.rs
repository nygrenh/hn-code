//! The question which model writes a summary: reading it, answering it and its end.
use crate::prelude::*;

use client_present::{
    ActionNews, ChoiceStep, EndedQuestion, choice_card, choice_closed, use_profile,
};
use client_runtime::ClientSnapshot;
use client_state::re_exports::{DeviceId, ItemId, ProfileId, SummaryChoiceId};
use client_state::view::{
    Actor, ChoiceEnd, DeviceInfoView, Intent, IntentAction, Mutation, ReadRequest, SessionView,
    SummaryWriter, Target,
};

use super::super::render::{QuestionShown, RenderMsg};
use super::Ui;
use crate::approval::other_device;
use crate::error::sentences;

/// This client's newest action on `target`.
fn news(snapshot: &ClientSnapshot, target: Target) -> ActionNews<'_> {
    ActionNews {
        pending: snapshot.pending_for(target),
        outcome: snapshot.outcome_for(target),
    }
}

impl Ui<'_> {
    /// The question to show now. Reads what its answers mean and reports an end from elsewhere.
    pub(in crate::tui) async fn follow_choice(
        &mut self,
        view: &SessionView,
        snapshot: &ClientSnapshot,
    ) -> Result<Option<QuestionShown>, Error> {
        let own = self.client.own_device(self.master);
        let news = |target| news(snapshot, target);
        let queue = snapshot.queue(self.session).map(AsRef::as_ref);
        if let Some(ended) = self.question.ended(view, own, queue, news) {
            let text = ended_text(&ended, own, &self.devices());
            self.send(RenderMsg::Notice(text)).await?;
        }
        let remote = |read: &ReadRequest| snapshot.remote(read);
        if let Some(read) = self.question.next(view, remote) {
            if self.client.handle().intent(Intent::Read(read)).is_err() {
                self.question.again();
            }
            // Names the device that answers first; a failed read leaves it unnamed.
            let devices = Intent::Read(ReadRequest::ListDevices(self.master));
            match self.client.handle().intent(devices) {
                Ok(_) | Err(_) => {}
            }
        }
        let card = choice_card(view, queue, remote, news);
        Ok(card.map(|card| {
            let by = match card.step {
                ChoiceStep::Ended(end) => answered_by(end),
                _ => None,
            };
            let other = other_device(by, own, &self.devices());
            QuestionShown { card, other }
        }))
    }

    pub(super) async fn answer_choice(
        &mut self,
        choice: SummaryChoiceId,
        writer: SummaryWriter,
    ) -> Result<(), Error> {
        let answer = Mutation::RespondSummaryChoice {
            session: self.session,
            choice,
            writer,
        };
        self.intent(Intent::Mutate(answer)).await
    }

    /// Has the previous model answer the waiting message, without a summary.
    pub(super) async fn use_old_model(
        &mut self,
        item: ItemId,
        profile: ProfileId,
    ) -> Result<(), Error> {
        let snapshot = self.client.handle().snapshot();
        let queue = snapshot.queue(self.session);
        let Some(row) = queue.and_then(|queue| queue.row(item)) else {
            let text = String::from("not sent: the queue is still being read, try again");
            self.send(RenderMsg::Notice(text)).await?;
            return self.paint().await;
        };
        let change = use_profile(self.session, &row.item, profile);
        self.intent(Intent::Mutate(change)).await
    }

    /// Takes the waiting request back, whatever its text is by now.
    pub(super) async fn remove_request(&mut self, item: ItemId) -> Result<(), Error> {
        let cancel = Mutation::CancelQueueItem {
            session: self.session,
            item,
            expected_revision: None,
        };
        self.intent(Intent::Mutate(cancel)).await
    }

    /// Says why this device's answer was not taken.
    pub(in crate::tui) async fn choice_refused(
        &mut self,
        end: ChoiceEnd,
        action: Option<IntentAction>,
    ) -> Result<(), Error> {
        let snapshot = self.client.handle().snapshot();
        let question = action.and_then(|action| match action.target {
            Target::SummaryChoice(choice) => {
                let view = snapshot.session(self.session)?;
                Some(&view.choices.get(*choice.id())?.question)
            }
            _ => None,
        });
        let own = self.client.own_device(self.master);
        let other = other_device(answered_by(end), own, &self.devices());
        let text = sentences(&choice_closed(end, question, other.as_deref()));
        self.send(RenderMsg::Notice(text)).await
    }
}

/// Who answered, if somebody did.
pub(crate) const fn answered_by(end: ChoiceEnd) -> Option<Actor> {
    match end {
        ChoiceEnd::Answered { by, .. } => Some(by),
        ChoiceEnd::Withdrawn(_) => None,
    }
}

/// How a question that was on screen ended.
pub(crate) fn ended_text(
    ended: &EndedQuestion,
    own: Option<DeviceId>,
    listed: &[DeviceInfoView],
) -> String {
    let other = other_device(answered_by(ended.end), own, listed);
    let question = Some(&ended.question);
    format!(
        "{}.",
        client_present::choice_ended(ended.end, question, other.as_deref())
    )
}
