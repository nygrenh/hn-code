//! Validated script source and options.
use crate::prelude::*;

use std::{fmt, time::Duration};

/// Largest script source, in bytes.
pub const MAX_SCRIPT_SOURCE_BYTES: usize = 1024 * 1024;
/// Longest script-active clock allowance.
pub const MAX_SCRIPT_TIMEOUT: Duration = Duration::from_secs(120);
/// Largest retained script output.
pub const MAX_SCRIPT_OUTPUT_BYTES: u32 = 8 * 1024 * 1024;

/// Script source that passed the size and character checks.
#[derive(Clone, Eq, PartialEq)]
pub struct ScriptSource(String);

impl ScriptSource {
    /// Validates `source`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `source` exceeds
    /// [`MAX_SCRIPT_SOURCE_BYTES`] or contains a NUL. No side effects.
    pub fn try_new(source: impl Into<String>) -> Result<Self, Error> {
        let source = source.into();
        if source.len() > MAX_SCRIPT_SOURCE_BYTES || source.contains('\0') {
            return Err(agent_err!(InvalidRequest, "script source is invalid"));
        }
        Ok(Self(source))
    }

    /// Borrows the source text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for ScriptSource {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ScriptSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ScriptSource")
            .field("bytes", &self.0.len())
            .finish()
    }
}

/// Validated options of one script run.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScriptOptions {
    timeout: Option<Duration>,
    max_output_bytes: Option<u32>,
}

impl ScriptOptions {
    /// Options with `timeout` capping only script-active time and a lowered output bound.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] for zero or above-host-cap values. No side effects.
    pub fn try_new(
        timeout: Option<Duration>,
        max_output_bytes: Option<u32>,
    ) -> Result<Self, Error> {
        if timeout.is_some_and(|timeout| timeout.is_zero() || timeout > MAX_SCRIPT_TIMEOUT)
            || max_output_bytes.is_some_and(|bytes| bytes == 0 || bytes > MAX_SCRIPT_OUTPUT_BYTES)
        {
            return Err(agent_err!(InvalidRequest, "script options are invalid"));
        }
        Ok(Self {
            timeout,
            max_output_bytes,
        })
    }

    /// Returns the cap on the script-active clock, if any.
    pub const fn timeout(self) -> Option<Duration> {
        self.timeout
    }

    /// Returns the optional lowered output cap.
    pub const fn max_output_bytes(self) -> Option<u32> {
        self.max_output_bytes
    }
}
