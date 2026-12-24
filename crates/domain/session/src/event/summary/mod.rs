//! Summary kinds: runs started and failed. A run that succeeds ends with its root.
use crate::prelude::*;

use std::num::{NonZeroU16, NonZeroU32};

use event_records::{self as records, BoundedText, Usage};
use id_base::{ItemId, SummaryChoiceId, SummaryId};
use work_queue::SummaryFocus;

use crate::{
    ModelChoice, RootPlace, SummaryCause, SummaryFailure, SummaryMethod,
    convert::{class_from_record, class_to_record, method_from_record, method_to_record},
    event::empty_ext,
};

/// A model began to write a summary of a branch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextSummaryStarted {
    /// The run.
    pub summary_id: SummaryId,
    /// The `summarise` item, or the item of the turn it runs in.
    pub item_id: ItemId,
    /// Where its root will be: after a turn for a command, else before a round.
    pub place: RootPlace,
    /// Why it runs.
    pub cause: SummaryCause,
    /// The answer that chose the writer.
    pub choice_id: Option<SummaryChoiceId>,
    /// The version of the request for a summary.
    pub prompt_version: NonZeroU16,
    /// The writer.
    pub writer: ModelChoice,
    /// Estimated tokens of the next request without the summary.
    pub tokens_before: u64,
}

impl ContextSummaryStarted {
    /// A command comes after a turn, and only a sent round can overflow.
    fn check(self) -> Result<Self, Error> {
        let fits = match (&self.cause, self.place.before_round()) {
            (SummaryCause::Command { .. }, round) => round.is_none(),
            (SummaryCause::Automatic, round) => round.is_some(),
            (SummaryCause::Overflow, round) => round.is_some_and(|round| round > NonZeroU32::MIN),
        };
        if fits {
            Ok(self)
        } else {
            Err(session_err!(
                InvalidEvent { field: "cause" },
                "a summary's cause does not fit its place"
            ))
        }
    }
}

impl TryFrom<records::ContextSummaryStarted> for ContextSummaryStarted {
    type Error = Error;

    fn try_from(body: records::ContextSummaryStarted) -> Result<Self, Error> {
        let cause = match (body.cause, body.focus) {
            (records::SummaryCause::Automatic, None) => SummaryCause::Automatic,
            (records::SummaryCause::Overflow, None) => SummaryCause::Overflow,
            (records::SummaryCause::Command, focus) => SummaryCause::Command {
                focus: focus
                    .map(|focus| SummaryFocus::new(focus.as_str()))
                    .transpose()
                    .map_err(|source| {
                        session_err!(InvalidEvent { field: "focus" }, "invalid focus", source)
                    })?,
            },
            _ => {
                return Err(session_err!(
                    InvalidEvent { field: "cause" },
                    "unknown summary cause, or a focus nobody asked for"
                ));
            }
        };
        Self {
            summary_id: body.summary_id,
            item_id: body.item_id,
            place: super::context::place(body.at_turn_id, body.before_round)?,
            cause,
            choice_id: body.choice_id,
            prompt_version: NonZeroU16::new(body.prompt_version).ok_or_else(|| {
                session_err!(
                    InvalidEvent {
                        field: "prompt_version"
                    },
                    "versions start at one"
                )
            })?,
            writer: ModelChoice {
                profile_id: body.profile_id,
                provider_kind: body.provider_kind,
                model: body.model,
            },
            tokens_before: body.tokens_before,
        }
        .check()
    }
}

impl TryFrom<ContextSummaryStarted> for records::ContextSummaryStarted {
    type Error = Error;

    fn try_from(event: ContextSummaryStarted) -> Result<Self, Error> {
        let event = event.check()?;
        let (cause, focus) = match event.cause {
            SummaryCause::Automatic => (records::SummaryCause::Automatic, None),
            SummaryCause::Overflow => (records::SummaryCause::Overflow, None),
            SummaryCause::Command { focus } => (records::SummaryCause::Command, focus),
        };
        Ok(Self {
            summary_id: event.summary_id,
            item_id: event.item_id,
            at_turn_id: event.place.turn(),
            before_round: event.place.before_round().map(NonZeroU32::get),
            cause,
            focus: focus
                .map(|focus| BoundedText::new(focus.as_str()))
                .transpose()
                .map_err(crate::convert::record_error)?,
            choice_id: event.choice_id,
            prompt_version: event.prompt_version.get(),
            profile_id: event.writer.profile_id,
            provider_kind: event.writer.provider_kind,
            model: event.writer.model,
            tokens_before: event.tokens_before,
            ext: empty_ext(),
        })
    }
}

/// A summary was not written. Nothing a request reads changed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextSummaryFailed {
    /// The run.
    pub summary_id: SummaryId,
    /// Why.
    pub failure: SummaryFailure,
    /// A sanitised message.
    pub message: Option<BoundedText<1024>>,
    /// How much the writer was last given; `None` before its first request.
    pub method: Option<SummaryMethod>,
    /// Model requests made.
    pub requests: u16,
    /// Their usage together.
    pub usage: Usage,
    /// How long the run took.
    pub latency_ms: u64,
}

impl ContextSummaryFailed {
    fn check(self) -> Result<Self, Error> {
        if self.method.is_none() && self.requests > 0 {
            return Err(session_err!(
                InvalidEvent { field: "method" },
                "a request of a summary was given something to read"
            ));
        }
        Ok(self)
    }
}

impl TryFrom<records::ContextSummaryFailed> for ContextSummaryFailed {
    type Error = Error;

    fn try_from(body: records::ContextSummaryFailed) -> Result<Self, Error> {
        Self {
            summary_id: body.summary_id,
            failure: match body.failure {
                records::SummaryFailure::Model(class) => {
                    SummaryFailure::Model(class_from_record(class)?)
                }
                records::SummaryFailure::UnusableAnswer => SummaryFailure::UnusableAnswer,
                records::SummaryFailure::NotSmaller => SummaryFailure::NotSmaller,
                records::SummaryFailure::TooLong => SummaryFailure::TooLong,
                records::SummaryFailure::Stopped => SummaryFailure::Stopped,
                records::SummaryFailure::Interrupted => SummaryFailure::Interrupted,
            },
            message: body.message,
            method: body.method.map(method_from_record).transpose()?,
            requests: body.requests,
            usage: body.usage,
            latency_ms: body.latency_ms,
        }
        .check()
    }
}

impl TryFrom<ContextSummaryFailed> for records::ContextSummaryFailed {
    type Error = Error;

    fn try_from(event: ContextSummaryFailed) -> Result<Self, Error> {
        let event = event.check()?;
        Ok(Self {
            summary_id: event.summary_id,
            failure: match event.failure {
                SummaryFailure::Model(class) => {
                    records::SummaryFailure::Model(class_to_record(class))
                }
                SummaryFailure::UnusableAnswer => records::SummaryFailure::UnusableAnswer,
                SummaryFailure::NotSmaller => records::SummaryFailure::NotSmaller,
                SummaryFailure::TooLong => records::SummaryFailure::TooLong,
                SummaryFailure::Stopped => records::SummaryFailure::Stopped,
                SummaryFailure::Interrupted => records::SummaryFailure::Interrupted,
            },
            message: event.message,
            method: event.method.map(method_to_record),
            requests: event.requests,
            usage: event.usage,
            latency_ms: event.latency_ms,
            ext: empty_ext(),
        })
    }
}
