//! Durable failure classes (S3-1 §6).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::fmt;

/// Largest stored failure message in bytes.
const MAX_FAILURE_MESSAGE_BYTES: usize = 1024;

text_enum!(
    /// Why an item failed.
    FailureClass, "failure_class" {
        /// The provider rejected the credentials.
        ProviderAuth = "provider_auth",
        /// The provider rate limited the call.
        ProviderRateLimited = "provider_rate_limited",
        /// The provider is unavailable.
        ProviderUnavailable = "provider_unavailable",
        /// A provider deadline expired.
        ProviderTimeout = "provider_timeout",
        /// The provider's response was invalid.
        ProviderInvalidResponse = "provider_invalid_response",
        /// The provider rejected the request.
        ProviderInvalidRequest = "provider_invalid_request",
        /// The context exceeds the model's limit.
        ContextTooLarge = "context_too_large",
        /// No model profile is configured.
        NoProfile = "no_profile",
        /// The turn hit its active budget.
        TurnBudgetExceeded = "turn_budget_exceeded",
        /// A workspace operation failed.
        WorkspaceError = "workspace_error",
        /// The project folder stayed busy past `resource_wait_max`.
        WorkspaceBusy = "workspace_busy",
        /// Another resource stayed busy past `resource_wait_max`.
        ResourceBusy = "resource_busy",
        /// An internal failure.
        Internal = "internal",
        /// A queued change no longer applied when its turn came.
        Rejected = "rejected",
        /// The provider refused the call for billing reasons, such as no credits.
        ProviderBilling = "provider_billing",
        /// The provider has no endpoint for the model that the account may use.
        ProviderModelUnavailable = "provider_model_unavailable",
        /// The last reply reached its output limit.
        OutputLimit = "output_limit",
        /// The provider's content filter stopped the last reply.
        ContentFilter = "content_filter",
        /// The conversation could not be summarised.
        SummaryFailed = "summary_failed",
    }
);

/// A safe human failure message, cut to 1024 bytes at a character boundary.
#[derive(Clone, Eq, Hash, PartialEq)]
pub struct FailureMessage(String);

impl FailureMessage {
    /// Builds a message; reporting a failure must not fail, so it truncates.
    pub fn truncated(text: &str) -> Self {
        let mut message = String::with_capacity(text.len().min(MAX_FAILURE_MESSAGE_BYTES));
        for character in text.chars() {
            if message.len() + character.len_utf8() > MAX_FAILURE_MESSAGE_BYTES {
                break;
            }
            message.push(character);
        }
        Self(message)
    }

    /// Borrows the message.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for FailureMessage {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl From<FailureMessage> for String {
    fn from(value: FailureMessage) -> Self {
        value.0
    }
}

impl fmt::Debug for FailureMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "FailureMessage({} bytes)", self.0.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_message_borrows_and_converts_to_string() {
        let message = FailureMessage::truncated("failed");
        assert_eq!(message.as_ref(), "failed");
        let text: String = message.into();
        assert_eq!(text, "failed");
    }
}
