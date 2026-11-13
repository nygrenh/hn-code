//! Terminal command results.
use crate::prelude::*;

use std::time::Duration;

/// How the executor ended a process group it had to stop.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Termination {
    /// No process was started.
    NotStarted,
    /// The group was gone within the kill grace after SIGTERM.
    Terminated,
    /// The group outlived the grace and was sent SIGKILL.
    Killed,
}

/// Terminal classification of one execution.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CommandStatus {
    /// The command exited on its own with `code`.
    Exited {
        /// Exit code of the direct child.
        code: i32,
    },
    /// The direct child was ended by a signal it did not get from the executor.
    Signaled {
        /// Signal number.
        signal: i32,
    },
    /// The effective deadline elapsed.
    TimedOut {
        /// How the group was stopped.
        termination: Termination,
    },
    /// The caller's cancellation token fired.
    Cancelled {
        /// How the group was stopped.
        termination: Termination,
    },
}

impl CommandStatus {
    /// Reports whether the command exited with code zero.
    pub const fn success(&self) -> bool {
        matches!(self, Self::Exited { code: 0 })
    }
}

/// The spool published as a blob because the output exceeded the preview.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SpooledOutput {
    digest: BlobDigest,
    size: u64,
    truncated: bool,
}

impl SpooledOutput {
    /// Describes a published spool; `truncated` means the spool cap dropped output.
    pub const fn new(digest: BlobDigest, size: u64, truncated: bool) -> Self {
        Self {
            digest,
            size,
            truncated,
        }
    }

    /// Returns the blob digest.
    pub const fn digest(&self) -> BlobDigest {
        self.digest
    }

    /// Returns the blob size.
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// Reports whether the spool cap dropped part of the output.
    pub const fn truncated(&self) -> bool {
        self.truncated
    }
}

/// Combined stdout and stderr, in arrival order: a tail preview plus an optional blob.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandOutput {
    preview: Vec<u8>,
    total_bytes: u64,
    blob: Option<SpooledOutput>,
}

impl CommandOutput {
    /// Pairs the last `preview` bytes of `total_bytes` with the published spool, if any.
    ///
    /// # Errors
    /// [`ErrorKind::Internal`] when the preview is longer than the output, or when output
    /// beyond the preview has no blob.
    ///
    /// # Panics
    /// Never.
    pub fn new(
        preview: Vec<u8>,
        total_bytes: u64,
        blob: Option<SpooledOutput>,
    ) -> Result<Self, Error> {
        let shown = u64::try_from(preview.len()).unwrap_or(u64::MAX);
        if shown > total_bytes || (shown < total_bytes && blob.is_none()) {
            return Err(exec_err!(Internal, "command output accounting is invalid"));
        }
        Ok(Self {
            preview,
            total_bytes,
            blob,
        })
    }

    /// Returns the inline tail preview.
    pub fn preview(&self) -> &[u8] {
        &self.preview
    }

    /// Returns the bytes the command wrote to stdout and stderr together.
    pub const fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    /// Returns how many leading bytes the preview leaves out.
    pub fn omitted_prefix_bytes(&self) -> u64 {
        self.total_bytes
            .saturating_sub(u64::try_from(self.preview.len()).unwrap_or(u64::MAX))
    }

    /// Reports whether the preview is not the whole output.
    pub fn truncated(&self) -> bool {
        self.omitted_prefix_bytes() > 0
    }

    /// Returns the full output blob when the preview is truncated.
    pub const fn blob(&self) -> Option<SpooledOutput> {
        self.blob
    }

    /// Consumes the value and returns the preview bytes.
    pub fn into_preview(self) -> Vec<u8> {
        self.preview
    }
}

/// Terminal result: everything started was stopped, reaped and drained.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandResult {
    status: CommandStatus,
    output: CommandOutput,
    elapsed: Duration,
}

impl CommandResult {
    /// Builds a result.
    pub const fn new(status: CommandStatus, output: CommandOutput, elapsed: Duration) -> Self {
        Self {
            status,
            output,
            elapsed,
        }
    }

    /// Returns the terminal classification.
    pub const fn status(&self) -> CommandStatus {
        self.status
    }

    /// Returns the captured output.
    pub const fn output(&self) -> &CommandOutput {
        &self.output
    }

    /// Returns wall time from the call to cleanup, including any slot wait.
    pub const fn elapsed(&self) -> Duration {
        self.elapsed
    }

    /// Consumes the result and returns its output.
    pub fn into_output(self) -> CommandOutput {
        self.output
    }
}
