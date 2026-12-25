//! The question which model writes a summary: answering it, and what each answer means.
use crate::prelude::*;

use session::{
    SummaryWriter,
    re_exports::{IdempotencyKey, SummaryChoiceId},
};
use tokio::sync::oneshot;
use work_queue::Actor;

use super::{Control, SessionHandle, receive, send};
use crate::{Inbox, SummaryChoiceView};

/// Choose which model writes the summary (control inbox).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RespondSummaryChoiceRequest {
    /// The question.
    pub choice: SummaryChoiceId,
    /// The answer.
    pub writer: SummaryWriter,
    /// Who answers; set by the endpoint from the connection.
    pub by: Actor,
    /// The idempotency key.
    pub key: IdempotencyKey,
}

/// A committed answer: this one, or a replay of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SummaryChoiceResponded {
    /// The question.
    pub choice: SummaryChoiceId,
    /// The model that writes.
    pub writer: SummaryWriter,
    /// The key was seen before with the same answer.
    pub replayed: bool,
}

impl SessionHandle {
    /// Answers the question which model writes a summary; the first answer wins.
    ///
    /// # Errors
    ///
    /// `Busy`, `Unavailable`, `Archived`, `IdempotencyConflict`, `NotFound{SummaryChoice}`,
    /// `SummaryChoiceClosed` with how the question ended when it is no longer open, and store
    /// failures as for `enqueue`. Nothing changes on error.
    pub async fn respond_summary_choice(
        &self,
        request: RespondSummaryChoiceRequest,
    ) -> Result<SummaryChoiceResponded, Error> {
        let (reply, answer) = oneshot::channel();
        send(
            &self.inner.control,
            Control::RespondSummaryChoice(request, reply),
            Inbox::Control,
        )?;
        receive(answer).await
    }

    /// Reads a question, and while it is open what each answer would send where.
    ///
    /// The actor only copies the question; the estimates are made in this future.
    ///
    /// # Errors
    ///
    /// `Busy`, `Unavailable`, `NotFound{SummaryChoice}`, `Timeout`, and `Port` when a profile
    /// or the conversation could not be read. No side effects.
    ///
    /// # Cancellation
    ///
    /// Dropping the future changes nothing. Each read has its own deadline; the caller
    /// bounds the whole.
    pub async fn summary_choice(
        &self,
        choice: SummaryChoiceId,
    ) -> Result<SummaryChoiceView, Error> {
        let (reply, answer) = oneshot::channel();
        send(
            &self.inner.control,
            Control::ReadSummaryChoice(choice, reply),
            Inbox::Control,
        )?;
        receive(answer).await?.view().await
    }
}
