//! Asking which model writes a summary, answering, and withdrawing the question.
use crate::prelude::*;

use id_base::{ItemId, SummaryChoiceId};
use time_base::Timestamp;
use work_queue::{Actor, Attribution, ItemState};

use crate::{
    ChoiceEnd, ChoiceQuestion, ChoiceSize, CommitBuilder, ConflictCurrent, IdSource,
    IdempotencyRecord, ModelChoice, PlannedCommit, Session, SummaryChoiceAsked,
    SummaryChoiceRecord, SummaryChoiceResolved, SummaryWriter, WithdrawnReason,
};

/// Why the head of the turn lane needs an answer first.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChoiceNeed {
    /// The item that waits.
    pub item: ItemId,
    /// What to ask.
    pub question: ChoiceQuestion,
    /// By how much the conversation does not fit.
    pub size: ChoiceSize,
}

impl Session {
    /// Plans a question. One about something else that is still open is withdrawn with it.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Validation`] with `ChoiceAlreadyOpen` when this question is open, with
    /// `ChoiceMismatch` when it does not fit the conversation, with `ChoiceWithoutItem` unless
    /// `item` is queued and came from a person, and the errors of the builder and `ids`.
    pub fn ask_choice(
        &self,
        need: ChoiceNeed,
        at: Timestamp,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let mut builder = self.begin(at);
        if self
            .state
            .choices()
            .pending()
            .is_some_and(|open| open.question != need.question)
        {
            builder.settle_choice(need.item, Some(&need.question.new), ids)?;
        }
        builder.event(
            ids.event_id()?,
            Actor::Master,
            SummaryChoiceAsked {
                choice_id: ids.summary_choice_id()?,
                item_id: need.item,
                question: need.question,
                size: need.size,
            },
        )?;
        builder.finish()
    }

    /// Plans a person's answer; the first one wins.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] for an unknown question, [`ErrorKind::Conflict`] with
    /// [`ConflictCurrent::ChoiceClosed`] when it was answered or withdrawn before, and the
    /// errors of the builder and `ids`.
    pub fn answer_choice(
        &self,
        choice: SummaryChoiceId,
        writer: SummaryWriter,
        by: Attribution,
        idempotency: Option<IdempotencyRecord>,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let record = self.state.choices().get(choice).ok_or_else(|| {
            session_err!(
                NotFound {
                    entity: SessionEntity::SummaryChoice
                },
                "no such question"
            )
        })?;
        if record.resolution.is_some() {
            return Err(session_err!(
                Conflict {
                    entity: SessionEntity::SummaryChoice,
                    field: "writer",
                    current: ConflictCurrent::ChoiceClosed
                },
                "the question is closed"
            ));
        }
        let mut builder = self.begin(by.at);
        let end = ChoiceEnd::Answered(writer);
        builder.event(
            ids.event_id()?,
            by.by,
            SummaryChoiceResolved {
                choice_id: choice,
                end,
            },
        )?;
        if let Some(record) = idempotency {
            builder.idempotency(record);
        }
        builder.finish()
    }
}

impl CommitBuilder<'_> {
    /// Ends the open question because `item` goes on without it, to `model`.
    pub(crate) fn settle_choice(
        &mut self,
        item: ItemId,
        model: Option<&ModelChoice>,
        ids: &mut dyn IdSource,
    ) -> Result<(), Error> {
        let Some(open) = self.open_choice() else {
            return Ok(());
        };
        let reason = if open.item_id != item {
            WithdrawnReason::ConversationChanged
        } else if model == Some(&open.question.new) {
            WithdrawnReason::FitsNow
        } else {
            WithdrawnReason::ModelChanged
        };
        self.withdraw_choice(reason, Actor::Master, ids)
    }

    /// Ends the open question once the item that waited for it no longer does.
    ///
    /// Call it after the queue changes of a commit that may end a queued item.
    ///
    /// # Errors
    ///
    /// The errors of [`event`](Self::event) and `ids`.
    pub fn withdraw_gone_choice(&mut self, by: Actor, ids: &mut dyn IdSource) -> Result<(), Error> {
        let waits = self
            .open_choice()
            .is_none_or(|open| self.waits(open.item_id));
        if waits {
            return Ok(());
        }
        self.withdraw_choice(WithdrawnReason::MessageGone, by, ids)
    }

    /// Ends the open question, if there is one.
    pub(crate) fn withdraw_choice(
        &mut self,
        reason: WithdrawnReason,
        by: Actor,
        ids: &mut dyn IdSource,
    ) -> Result<(), Error> {
        let Some(choice_id) = self.open_choice().map(|open| open.choice_id) else {
            return Ok(());
        };
        let end = ChoiceEnd::Withdrawn(reason);
        self.event(
            ids.event_id()?,
            by,
            SummaryChoiceResolved { choice_id, end },
        )?;
        Ok(())
    }

    fn open_choice(&self) -> Option<&SummaryChoiceRecord> {
        self.session().state().choices().pending()
    }

    /// Whether `item` is still queued after the changes so far.
    pub(crate) fn waits(&self, item: ItemId) -> bool {
        let item = self.session().queue().item(item);
        item.is_some_and(|item| item.state() == &ItemState::Queued)
    }
}
