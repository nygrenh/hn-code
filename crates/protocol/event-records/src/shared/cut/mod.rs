//! Why a turn's last reply was cut off.
use crate::prelude::*;

use serde::{Deserialize, Serialize};

use crate::check::{Check, CheckMode};

/// What ended the last reply before the model did. Closed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ReplyCut {
    /// The reply used all the output it was allowed.
    OutputLimit {
        /// Output tokens of the reply, including reasoning; 0 when not reported.
        output_tokens: u64,
        /// Reasoning tokens of the reply; 0 when not reported.
        reasoning_tokens: u64,
        /// The limit that was reached.
        limit: OutputLimit,
    },
    /// The provider's content filter stopped the reply.
    ContentFilter,
}

/// Whose output limit a reply reached. Closed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum OutputLimit {
    /// The limit set in the model profile.
    Profile {
        /// The profile's limit.
        tokens: u32,
    },
    /// The conversation and the reply filled the context window.
    ContextWindow {
        /// The window's size.
        tokens: u64,
    },
    /// A limit of the provider or server, below what hn-code allowed.
    Provider,
    /// The provider reported no token counts to tell by.
    Unknown,
}

impl Check for ReplyCut {
    fn check(&self, _: CheckMode) -> Result<(), Error> {
        Ok(())
    }
}
