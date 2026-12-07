//! The git implementation of the `hn_code_worktree::Workspace` port.
//!
//! [`GitWorkspace`] runs the `git` CLI as async child processes in their own
//! process tree (a unix process group or a Windows job object),
//! non-interactively and with inherited `GIT_*` repository overrides removed.
//! Each child is bounded by the caller's `OperationControl`; on expiry or
//! cancellation the whole tree is killed and the child reaped before the call
//! returns.
//!
//! Error kinds (translated to `hn_code_worktree::ErrorKind` at the port):
//! `Collision`, `Dirty`, `NotFound`, `NotARepository`, `NotFastForward`,
//! `Spawn`, `InvalidConfiguration`, `Git`, `Io`, `OutputTooLarge`, `Timeout`,
//! `Cancelled`, `Cleanup`, `Sink`, `Internal`.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    worktree_git_err {
        Collision,
        Dirty,
        NotFound,
        NotARepository,
        NotFastForward,
        Spawn,
        InvalidConfiguration,
        Git,
        Io,
        OutputTooLarge,
        Timeout,
        Cancelled,
        Cleanup,
        Sink,
        Internal
    }
);

pub use workspace::GitWorkspace;

mod git;
mod workspace;

pub mod prelude;

pub mod re_exports;
