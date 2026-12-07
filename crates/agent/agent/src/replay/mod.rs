use crate::prelude::*;

use std::fmt;

/// Largest accepted [`ReplayState`] body, in bytes.
pub const MAX_REPLAY_STATE_BYTES: usize = 4 * 1024 * 1024;

const OPENROUTER_REASONING_DETAILS_V1: &str = "openrouter.reasoning_details.v1";

/// The encoding of a [`ReplayState`] body. A closed set: one variant per adapter format.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ReplayFormat {
    /// OpenRouter's merged `reasoning_details` array as JSON.
    OpenRouterReasoningDetailsV1,
}

impl ReplayFormat {
    /// Returns the stable tag recorded in `ModelCallCompleted.replay`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenRouterReasoningDetailsV1 => OPENROUTER_REASONING_DETAILS_V1,
        }
    }
}

impl TryFrom<&str> for ReplayFormat {
    type Error = Error;

    /// Parses a stable tag.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] for an unknown tag. No side effects.
    fn try_from(tag: &str) -> Result<Self, Error> {
        match tag {
            OPENROUTER_REASONING_DETAILS_V1 => Ok(Self::OpenRouterReasoningDetailsV1),
            _ => Err(agent_err!(InvalidRequest, "replay format is unknown")),
        }
    }
}

impl fmt::Display for ReplayFormat {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Opaque provider state of one round that must be sent back unmodified,
/// such as encrypted or signed reasoning.
///
/// Only the adapter that emitted a format reads its body; hn-code stores and
/// replays it verbatim. Debug shows the size only.
#[derive(Clone, Eq, Hash, PartialEq)]
pub struct ReplayState {
    format: ReplayFormat,
    json: String,
}

impl ReplayState {
    /// Validates a replay body.
    ///
    /// The body is not parsed here; the adapter of `format` owns its syntax.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `json` is empty or exceeds
    /// [`MAX_REPLAY_STATE_BYTES`]. No side effects.
    pub fn try_new(format: ReplayFormat, json: impl Into<String>) -> Result<Self, Error> {
        let json = json.into();
        if json.is_empty() {
            return Err(agent_err!(InvalidRequest, "replay state is empty"));
        }
        if json.len() > MAX_REPLAY_STATE_BYTES {
            return Err(agent_err!(
                InvalidRequest,
                "replay state exceeds the size bound"
            ));
        }
        Ok(Self { format, json })
    }

    /// Returns the body's format.
    pub const fn format(&self) -> ReplayFormat {
        self.format
    }

    /// Borrows the body.
    pub fn json(&self) -> &str {
        &self.json
    }

    /// Returns the body.
    pub fn into_json(self) -> String {
        self.json
    }
}

impl fmt::Debug for ReplayState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReplayState")
            .field("format", &self.format)
            .field("json_bytes", &self.json.len())
            .finish()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ReplayState>();
    assert_send_sync::<ReplayFormat>();
};
