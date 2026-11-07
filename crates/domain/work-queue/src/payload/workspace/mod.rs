//! Workspace-lane payload values.
use crate::prelude::*;

use std::fmt;

use crate::text::invalid_value;

/// Most arguments of one command.
const MAX_ARGS: usize = 256;
/// Largest canonical encoding of an argv, matching the `payload_execute` bound.
const MAX_ARGV_ENCODED_BYTES: usize = 16_384;
/// Accepted command timeout range in milliseconds.
const EXECUTE_TIMEOUT_MILLIS: std::ops::RangeInclusive<u32> = 1000..=1_800_000;

bounded_text!(
    /// A commit message, 1 to 4096 bytes.
    CommitMessage, "commit_message", 1, 4096
);

bounded_text!(
    /// A target branch name, 1 to 255 bytes. No NUL, no leading `-`.
    BranchName, "target_branch", 1, 255, valid_branch_name
);

bounded_text!(
    /// A normalised path relative to the worktree root; empty means the root.
    WorkingDir, "cwd", 0, 1024, valid_working_dir
);

fn valid_branch_name(name: &str) -> bool {
    !name.starts_with('-') && !name.contains('\0')
}

fn valid_working_dir(path: &str) -> bool {
    path.is_empty()
        || (!path.contains(['\0', '\\'])
            && path.split('/').all(|part| !matches!(part, "" | "." | "..")))
}

/// Bytes of the canonical unsigned varint of `value`.
fn varint_len(mut value: usize) -> usize {
    let mut len = 1;
    while value >= 0x80 {
        value >>= 7;
        len += 1;
    }
    len
}

/// A command line: 1 to 256 arguments without NUL, the first non-empty.
#[derive(Clone, Eq, PartialEq)]
pub struct Argv(Vec<String>);

impl Argv {
    /// Validates a command line.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidValue`] for an empty or oversized argv, an
    /// empty program, an argument with NUL, or an encoding over the stored bound.
    pub fn new(args: Vec<String>) -> Result<Self, Error> {
        let program = args.first().is_some_and(|program| !program.is_empty());
        let encoded = args.iter().fold(varint_len(args.len()), |total, arg| {
            total
                .saturating_add(varint_len(arg.len()))
                .saturating_add(arg.len())
        });
        let clean = args.iter().all(|arg| !arg.contains('\0'));
        if program && clean && args.len() <= MAX_ARGS && encoded <= MAX_ARGV_ENCODED_BYTES {
            Ok(Self(args))
        } else {
            Err(invalid_value("argv"))
        }
    }

    /// Returns the arguments.
    pub fn as_slice(&self) -> &[String] {
        &self.0
    }
}

impl fmt::Debug for Argv {
    // Arguments can hold secrets, so only the count is shown.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Argv({} args)", self.0.len())
    }
}

/// A command timeout between 1 second and 30 minutes.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ExecuteTimeout(u32);

impl ExecuteTimeout {
    /// Validates a timeout in milliseconds.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidValue`] outside the accepted range.
    pub fn from_millis(millis: u32) -> Result<Self, Error> {
        if EXECUTE_TIMEOUT_MILLIS.contains(&millis) {
            Ok(Self(millis))
        } else {
            Err(invalid_value("timeout"))
        }
    }

    /// Returns the timeout in milliseconds.
    pub const fn as_millis(self) -> u32 {
        self.0
    }
}

/// An `execute` item's command.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExecuteCommand {
    /// The command line.
    pub argv: Argv,
    /// The working directory.
    pub cwd: WorkingDir,
    /// The time limit.
    pub timeout: ExecuteTimeout,
}

impl ExecuteCommand {
    pub(crate) fn text_bytes(&self) -> usize {
        let args: usize = self.argv.as_slice().iter().map(String::len).sum();
        args + self.cwd.as_str().len()
    }
}

/// The branch an `apply` item targets.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApplyTarget {
    /// The project's default branch.
    DefaultBranch,
    /// A named branch.
    Branch(BranchName),
}

impl ApplyTarget {
    pub(crate) fn text_bytes(&self) -> usize {
        match self {
            Self::DefaultBranch => 0,
            Self::Branch(name) => name.as_str().len(),
        }
    }
}

text_enum!(
    /// How an `apply` item integrates.
    ApplyStrategy, "apply_strategy" {
        /// Fast-forward only.
        FastForward = "fast_forward",
    }
);
