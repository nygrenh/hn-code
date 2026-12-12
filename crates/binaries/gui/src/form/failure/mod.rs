//! Why a submission phase stopped and how it can be resumed.
use crate::prelude::*;

use client_present::{NextStep, Wording};
use client_state::view::IntentFailure;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Recovery {
    Normal,
    ReplayRequest,
    VerifyProfile,
    RetryVerification,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PhaseFailure {
    Request(IntentFailure, Recovery),
    MissingConnection,
    SubmissionUnavailable,
    UnexpectedReply,
    AppStopped,
}

impl PhaseFailure {
    pub(crate) fn wording(&self) -> Wording {
        match self {
            Self::Request(failure, recovery) => {
                let mut wording = client_present::failure(failure, None);
                let guidance = match recovery {
                    Recovery::Normal => return wording,
                    Recovery::ReplayRequest => {
                        "The request may have reached the master. Retry sends the same request to recover its original result."
                    }
                    Recovery::VerifyProfile => {
                        "The profile may have been created. Retry checks the profile list first."
                    }
                    Recovery::RetryVerification => "Retry checks the master again.",
                };
                let detail = wording.detail.take().map_or_else(
                    || guidance.to_owned(),
                    |detail| format!("{detail} {guidance}"),
                );
                wording.with_detail(detail).with_next(NextStep::Retry)
            }
            Self::MissingConnection => Wording::label("Connect to the master, then try again"),
            Self::SubmissionUnavailable => {
                Wording::label("The app could not send the request").with_next(NextStep::Retry)
            }
            Self::UnexpectedReply => Wording::label("The master sent an unexpected reply")
                .with_detail("Retry checks what was recorded first."),
            Self::AppStopped => Wording::label("The app stopped before the master answered")
                .with_detail("Check the current state before trying again."),
        }
    }
}
