//! What allow-rules see of one call, derived purely from its arguments.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use std::fmt;

/// The parts of a call that allow-rules match: an exact argv and touched paths.
///
/// Built by [`Tool::policy_subject`](crate::Tool::policy_subject). The default,
/// [`Self::opaque`], has neither, so only rules that match any arguments apply.
/// A shell command without a safe argv keeps its text for display; no rule reads it.
#[derive(Clone, Default, Eq, Hash, PartialEq)]
pub struct PolicySubject {
    argv: Option<Vec<String>>,
    paths: Vec<String>,
    command: Option<String>,
}

impl PolicySubject {
    /// A call whose arguments no argv or path rule can match.
    pub fn opaque() -> Self {
        Self::default()
    }

    /// A call that runs exactly `argv`.
    pub fn from_argv(argv: Vec<String>) -> Self {
        Self {
            argv: Some(argv),
            ..Self::default()
        }
    }

    /// A call that runs the whole shell line `command`, whose argv cannot be known.
    pub fn from_opaque_command(command: impl Into<String>) -> Self {
        Self {
            command: Some(command.into()),
            ..Self::default()
        }
    }

    /// A call that touches `paths`: `/`-separated and relative to the folder root.
    pub fn from_paths(paths: Vec<String>) -> Self {
        Self {
            paths,
            ..Self::default()
        }
    }

    /// Returns the exact argv, if the call has one that is safe to match.
    pub fn argv(&self) -> Option<&[String]> {
        self.argv.as_deref()
    }

    /// Returns the shell line of a command without a safe argv.
    pub fn opaque_command(&self) -> Option<&str> {
        self.command.as_deref()
    }

    /// Returns the touched paths; empty when unknown.
    pub fn paths(&self) -> &[String] {
        &self.paths
    }
}

impl fmt::Debug for PolicySubject {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Arguments may carry secrets: only shapes are shown.
        formatter
            .debug_struct("PolicySubject")
            .field("argv_words", &self.argv.as_ref().map(Vec::len))
            .field("paths", &self.paths.len())
            .field("command_bytes", &self.command.as_ref().map(String::len))
            .finish()
    }
}
