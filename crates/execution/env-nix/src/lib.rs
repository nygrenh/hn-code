//! A project's Nix dev shell as a fixed, filtered command environment.
//!
//! The steps are separate so that each can be approved:
//!
//! 1. [`NixEnvironments::inspect`] reads the declared input files from the current git
//!    commit into a [`SourceSnapshot`]. Nix does not run. A declared file that differs
//!    from the commit, and a lock entry that is local or not pinned, is refused.
//! 2. [`NixEnvironments::capture`] evaluates and builds the dev shell from that snapshot
//!    alone. A file that was not declared does not exist for the evaluation.
//! 3. [`NixEnvironments::probe`] later tells whether the declared files still match.
//!
//! A [`CapturedEnvironment`] holds only variables of the [`VariableAllowlist`], and every
//! store path in them is kept from garbage collection until
//! [`NixEnvironments::release`]. Its [`EnvironmentIdentity`] covers the source, the
//! system, the dev shell, the variables and how commands find their shell.
//!
//! `shellHook` never runs, and `nixConfig` of a flake is never trusted. Nix runs with a
//! home of its own, so the user's Nix configuration, registries, access tokens and
//! trusted flake settings do not apply; those of the system do.
//!
//! Builds run in the Nix daemon, outside this crate's process trees. Ending the client
//! makes the daemon end them, which this crate cannot confirm.
#![forbid(unsafe_code)]

pub use captured::CapturedEnvironment;
pub use environments::{Freshness, NixEnvironments, NixEnvironmentsConfig, ShellRequest};
pub use integrity_base::{EnvironmentIdentity, SourceIdentity};
pub use nix::locate_nix;
pub use process::Control;
pub use source::{InputSet, MAX_SOURCE_BYTES, MAX_SOURCE_FILES, SourceSnapshot};
pub use variables::{
    DEFAULT_VARIABLES, MAX_TOTAL_BYTES, MAX_VALUE_BYTES, MAX_VARIABLES, VariableAllowlist,
};

error_base::define_error!(
    Error,
    ErrorKind,
    env_nix_err {
        // The request itself is malformed.
        InvalidRequest,
        // Nix is not installed or its daemon does not answer.
        Unavailable,
        // Nix dev shells do not exist on this platform.
        UnsupportedPlatform,
        // The installed Nix is not one this crate was proven with.
        UnsupportedVersion,
        // A declared file differs from the current commit.
        DirtySource,
        // An input cannot be bound to the snapshot.
        UnpinnedSource,
        // A size or count limit was passed.
        TooLarge,
        // Nix reported an error.
        Evaluation,
        // Nix or git answered something unexpected.
        InvalidOutput,
        // An allowed variable looks like it holds a credential.
        Secret,
        // The deadline passed.
        TimedOut,
        // The caller cancelled.
        Cancelled,
        // A process may still run; the reaper has it.
        Cleanup,
        // The environment is still in use.
        InUse,
        // No such environment is kept.
        NotFound,
        // The data directory could not be used.
        Io
    }
);

mod captured;
mod environments;
mod nix;
mod port;
mod process;
mod source;
mod variables;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
