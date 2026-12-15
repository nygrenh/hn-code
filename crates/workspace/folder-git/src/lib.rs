//! The git implementation of the `hn_code_folder::ChangeTracker` port.
//!
//! [`GitChangeTracker`] runs the `git` CLI as async child processes in their own
//! process tree (a unix process group or a Windows job object), non-interactively
//! and with inherited `GIT_*` repository overrides removed. Each child is bounded
//! by the caller's `OperationControl`; on expiry or cancellation the whole tree is
//! killed and the child reaped before the call returns.
//!
//! A snapshot is a tree written through a private index and object directory, so
//! the folder's index, refs, stash and object database are only read.
//!
//! Error kinds (translated to `hn_code_folder::ErrorKind` at the port):
//! `NotARepository`, `Spawn`, `InvalidConfiguration`, `Git`, `Io`, `OutputTooLarge`,
//! `Timeout`, `Cancelled`, `Cleanup`, `Internal`.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    folder_git_err {
        NotARepository,
        Spawn,
        InvalidConfiguration,
        Git,
        Io,
        OutputTooLarge,
        Timeout,
        Cancelled,
        Cleanup,
        Internal
    }
);

pub use tracker::GitChangeTracker;

mod git;
mod tracker;

pub mod prelude;

pub mod re_exports;
