//! Finished responses and durable failures.
use crate::prelude::*;

use client_state::re_exports::ProfileId;
use client_state::view::{Effects, FailureClass, InterruptReason, TurnFinish, TurnOutcome};

pub use cut::reply_cut;

mod cut;

/// Separate parts of a response ending.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Ending {
    /// Whether and how the response finished.
    pub outcome: Wording,
    /// The durable cause and suggested follow-up, if supplied.
    pub failure: Option<Wording>,
    /// Why work was interrupted, if reported.
    pub interruption: Option<Wording>,
    /// Whether actions may already have taken effect.
    pub effects: Option<Wording>,
    /// Whether subsequent cleanup failed to finish.
    pub cleanup: Option<Wording>,
    /// Untrusted provider text. Display it as a quote.
    pub provider_detail: Option<String>,
}

/// Describes a finished response using all reported details.
pub fn turn_ending(finish: &TurnFinish, profile: Option<ProfileId>) -> Ending {
    let mut outcome = finish
        .cut
        .map_or_else(|| turn_outcome(finish.outcome), reply_cut);
    if let Some(message) = finish
        .message
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        outcome = outcome.with_detail(message.to_owned());
    }
    Ending {
        outcome,
        failure: finish
            .failure_class
            .map(|class| failure_class(class, profile)),
        interruption: finish.interrupt_reason.map(|reason| {
            Wording::label(match reason {
                InterruptReason::Crash => "The master stopped unexpectedly",
                InterruptReason::Shutdown => "The master shut down",
                InterruptReason::Unknown(_) => "The reason for the interruption is unknown",
            })
        }),
        effects: finish.effects.map(effects),
        cleanup: finish
            .cleanup_incomplete
            .then(|| Wording::label("Cleanup was incomplete").with_next(NextStep::ReviewWorkspace)),
        provider_detail: finish.provider_detail.clone(),
    }
}

/// How a response ended.
pub const fn turn_outcome(outcome: TurnOutcome) -> Wording {
    Wording::label(match outcome {
        TurnOutcome::Completed => "Completed",
        TurnOutcome::Stopped => "Stopped",
        TurnOutcome::Failed => "Failed",
        TurnOutcome::Interrupted => "Interrupted",
        TurnOutcome::CutOff => "Cut off",
        TurnOutcome::Unknown(_) => "Unknown outcome",
    })
}

/// What the provider reported, with attribution.
pub fn provider_quote(detail: &str) -> String {
    format!("Provider said: \"{detail}\"")
}

/// Whether there may already be changes after an interruption.
pub const fn effects(effects: Effects) -> Wording {
    match effects {
        Effects::None => Wording::label("No changes were reported"),
        Effects::Possible => Wording::label("Some actions may already have taken effect")
            .with_next(NextStep::ReviewWorkspace),
        Effects::Unknown(_) => Wording::label("It is unknown whether any actions took effect")
            .with_next(NextStep::ReviewWorkspace),
    }
}

/// The cause of a durable failure and a relevant action.
pub fn failure_class(class: FailureClass, profile: Option<ProfileId>) -> Wording {
    match class {
        FailureClass::ProviderAuth => Wording::label("The provider rejected the API key")
            .with_next(NextStep::ReplaceKey { profile }),
        FailureClass::ProviderRateLimited => {
            Wording::label("The provider is rate limiting requests")
                .with_detail("Wait a moment and try again.")
                .with_next(NextStep::Retry)
        }
        FailureClass::ProviderBilling => Wording::label("The provider reported a billing problem")
            .with_detail("Check the provider account's credit, plan or spending limit.")
            .with_next(NextStep::ReviewBilling),
        FailureClass::ProviderUnavailable => Wording::label("The provider is unavailable")
            .with_detail("The provider could not be reached or failed to respond.")
            .with_next(NextStep::Retry),
        FailureClass::ProviderTimeout => {
            Wording::label("The provider took too long to answer").with_next(NextStep::Retry)
        }
        FailureClass::ProviderInvalidResponse => {
            Wording::label("The provider sent an unusable response").with_next(NextStep::Retry)
        }
        FailureClass::ProviderInvalidRequest => Wording::label("The provider refused the request")
            .with_detail("Check the model and the profile's settings.")
            .with_next(NextStep::ReviewProfile),
        FailureClass::ProviderModelUnavailable => Wording::label("The model is unavailable")
            .with_detail("The model is unavailable with this account or profile's settings.")
            .with_next(NextStep::ChooseModel),
        FailureClass::ContextTooLarge => {
            Wording::label("The conversation no longer fits the model")
                .with_detail(
                    "Retry, choose a model that supports more context, or start a new session.",
                )
                .with_next(NextStep::ChooseModel)
        }
        FailureClass::NoProfile => {
            Wording::label("The session needs a model profile").with_next(NextStep::ChooseProfile)
        }
        FailureClass::TurnBudgetExceeded => Wording::label("The response ran out of time"),
        FailureClass::WorkspaceError => {
            Wording::label("A workspace operation failed").with_next(NextStep::ReviewWorkspace)
        }
        FailureClass::WorkspaceBusy => {
            Wording::label("The workspace stayed busy too long").with_next(NextStep::Retry)
        }
        FailureClass::ResourceBusy => {
            Wording::label("A shared resource stayed busy too long").with_next(NextStep::Retry)
        }
        FailureClass::Internal => Wording::label("The master could not finish the operation"),
        FailureClass::Rejected => {
            Wording::label("The queued change no longer applies").with_next(NextStep::Refresh)
        }
        FailureClass::OutputLimit => {
            Wording::label("The reply reached its output limit").with_next(NextStep::ReviewProfile)
        }
        FailureClass::ContentFilter => {
            Wording::label("The provider's content filter stopped the reply")
                .with_next(NextStep::ChooseModel)
        }
        FailureClass::SummaryFailed => {
            Wording::label("The conversation was not summarised").with_next(NextStep::Retry)
        }
        FailureClass::Unknown(_) => Wording::label("The master reported an unfamiliar failure"),
    }
}
