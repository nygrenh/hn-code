//! What a failed turn means and what to do; never shows its class code.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{FailureClass, TurnFinish, TurnOutcome};

/// What `class` means and the next step.
pub(crate) fn human_turn_failure(class: FailureClass) -> &'static str {
    match class {
        FailureClass::ProviderAuth => {
            "The provider rejected the API key. Replace it in the model profile."
        }
        FailureClass::ProviderBilling => {
            "The provider account cannot pay for this. Add credits or pick another model."
        }
        FailureClass::ProviderRateLimited => {
            "The provider is rate limiting requests. Wait a moment, then retry."
        }
        FailureClass::ProviderUnavailable => "The provider could not be reached. Retry later.",
        FailureClass::ProviderTimeout => "The provider took too long to answer. Retry.",
        FailureClass::ProviderInvalidResponse => {
            "The provider's answer could not be used. Retry or pick another model."
        }
        FailureClass::ProviderInvalidRequest => {
            "The provider refused the request. Check the model and the profile's settings."
        }
        FailureClass::ProviderModelUnavailable => {
            "This model is not available with the account's or profile's settings. Pick \
             another model."
        }
        FailureClass::ContextTooLarge => {
            "The conversation no longer fits the model's context. Start a new session or pick \
             a larger model."
        }
        FailureClass::NoProfile => "No model profile is set. Choose one for the session.",
        FailureClass::RoundLimit => "The turn reached its tool-round limit.",
        FailureClass::TurnBudgetExceeded => "The turn used up its time budget.",
        FailureClass::WorkspaceError => "A workspace operation failed.",
        FailureClass::WorkspaceBusy => "The worktree stayed busy too long. Retry when it is free.",
        FailureClass::ResourceBusy => "A resource stayed busy too long. Retry later.",
        FailureClass::Internal => "hn-code had an internal problem. Check the master's log.",
        FailureClass::Rejected => "The queued change no longer applied.",
        _ => "The turn failed.",
    }
}

/// A finished turn's headline and the lines under it: the master's message
/// and the provider's own words, quoted so they never read as hn-code's.
pub(crate) fn ending_lines(finish: &TurnFinish) -> (String, Vec<String>) {
    let outcome = finish.outcome.to_string();
    let Some(class) = finish
        .failure_class
        .filter(|_| finish.outcome == TurnOutcome::Failed)
    else {
        let head = match &finish.message {
            Some(message) => format!("{outcome}: {message}"),
            None => outcome,
        };
        return (head, Vec::new());
    };
    let mut lines: Vec<String> = finish.message.iter().cloned().collect();
    lines.extend(
        finish
            .provider_detail
            .as_deref()
            .map(|detail| format!("Provider said: “{detail}”")),
    );
    (format!("Failed. {}", human_turn_failure(class)), lines)
}
