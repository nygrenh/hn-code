//! What a failed turn means and what to do, under its footer.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use client_state::view::FailureClass;

/// The next step for `class`; the rejected-key case names its profile.
pub(crate) fn failure_hint(class: FailureClass, profile: Option<&str>) -> Option<String> {
    let hint = match class {
        FailureClass::ProviderAuth => return Some(auth_hint(profile)),
        FailureClass::ProviderBilling => {
            "the provider account cannot pay for this request; add credits or pick another model"
        }
        FailureClass::ProviderRateLimited => {
            "the provider is rate limiting requests; wait a moment and retry"
        }
        FailureClass::ProviderUnavailable => {
            "the provider could not be reached or failed; retry later"
        }
        FailureClass::ProviderTimeout => "the provider took too long to answer; retry",
        FailureClass::ProviderInvalidResponse => {
            "the provider sent a response hn-code cannot use; retry or pick another model"
        }
        FailureClass::ProviderInvalidRequest => {
            "the provider refused the request; check the model and the profile's settings"
        }
        FailureClass::ProviderModelUnavailable => {
            "this model is not available with the account's or profile's settings; pick another \
             model"
        }
        FailureClass::ContextTooLarge => {
            "the conversation no longer fits the model's context; start a new session or pick a \
             larger model"
        }
        FailureClass::NoProfile => "no model profile is set; choose one for the session",
        FailureClass::RoundLimit => "the turn reached its tool-round limit",
        FailureClass::TurnBudgetExceeded => "the turn used up its time budget",
        FailureClass::WorkspaceError => "a workspace operation failed",
        FailureClass::WorkspaceBusy => "the worktree stayed busy too long; retry when it is free",
        FailureClass::ResourceBusy => "a resource stayed busy too long; retry later",
        FailureClass::Internal => "hn-code hit an internal problem; the master log has details",
        FailureClass::Rejected => "the queued change no longer applied",
        _ => return None,
    };
    Some(hint.to_owned())
}

/// The provider's own words, quoted so they never read as hn-code's.
pub(crate) fn provider_quote(detail: &str) -> String {
    format!("provider said: \"{detail}\"")
}

/// What to do about a rejected API key.
fn auth_hint(profile: Option<&str>) -> String {
    match profile {
        Some(name) => format!(
            "the provider rejected the API key of profile \"{name}\"; replace it with `hn-code profiles update \"{name}\" --set-key`"
        ),
        None => String::from(
            "the provider rejected the API key; replace it with `hn-code profiles update <profile> --set-key`",
        ),
    }
}
