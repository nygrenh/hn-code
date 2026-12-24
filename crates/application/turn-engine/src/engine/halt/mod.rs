//! Why the round loop ended early.
use crate::prelude::*;

use runtime_base::CancellationToken;
use session::re_exports::{FailureClass, FailureMessage};

use crate::{Disposition, TurnFailure, disposition};

/// Ends the round loop before the model finished.
#[derive(Debug)]
pub(crate) enum Halt {
    /// The token fired.
    Stop,
    /// The turn failed.
    Fail(Box<TurnFailure>),
}

impl Halt {
    pub(crate) fn fail(class: FailureClass, message: &str) -> Self {
        Self::Fail(Box::new(TurnFailure::new(class, message)))
    }

    pub(crate) fn budget() -> Self {
        Self::fail(
            FailureClass::TurnBudgetExceeded,
            "turn active budget is spent",
        )
    }

    /// The two ends that cancel pending approvals as a Stop does.
    pub(crate) fn is_stop_or_budget(&self) -> bool {
        match self {
            Self::Stop => true,
            Self::Fail(failure) => failure.class == FailureClass::TurnBudgetExceeded,
        }
    }

    pub(crate) fn invalid_response(message: &str) -> Self {
        Self::fail(FailureClass::ProviderInvalidResponse, message)
    }

    /// Maps an error. `Cancelled` is a Stop only when the token really fired.
    pub(crate) fn from_error(error: Error, cancel: &CancellationToken) -> Self {
        let (class, retry_after) = match error.kind() {
            ErrorKind::Agent { kind } => match disposition(&kind) {
                Disposition::Stop if cancel.is_cancelled() => return Self::Stop,
                Disposition::Stop => (FailureClass::Internal, None),
                Disposition::Failed { class, retry_after } => (class, retry_after),
            },
            ErrorKind::WorkspaceBusy => (FailureClass::WorkspaceBusy, None),
            ErrorKind::ResourceBusy => (FailureClass::ResourceBusy, None),
            ErrorKind::Port
            | ErrorKind::EnvironmentChanged
            | ErrorKind::InvalidConfig { .. }
            | ErrorKind::CorruptView { .. }
            | ErrorKind::Entropy => (FailureClass::Internal, None),
        };
        Self::Fail(Box::new(TurnFailure {
            class,
            message: FailureMessage::truncated(error.message()),
            retry_after,
            detail: agent::ProviderDetail::find(&error).cloned(),
            source: Some(error),
        }))
    }
}
