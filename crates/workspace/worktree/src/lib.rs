//! The `Workspace` port: per-session git worktrees and confined file access.
//!
//! - [`Workspace`] prepares, inspects, commits, applies, resolves and removes a
//!   session worktree. Every method takes an [`OperationControl`] (deadline and
//!   cancellation) and documents its partial-commit state.
//! - [`WorkspaceHandle`] is blocking, confined file access for tools;
//!   [`LocalWorkspaceHandle`] implements it on the local filesystem.
//! - Naming: [`WorktreePath::in_session_dir`] and [`BranchName::for_session`]
//!   own the `<session dir>/worktree` and `hn-code/<project-slug>/<session-id>` rules.
//!
//! Error kinds: `InvalidRequest{field}`, `NotARepository`, `NotFound`,
//! `Collision`, `Dirty`, `NotFastForward`, `PathEscape`, `TooLarge{limit}`,
//! `Git`, `Io`, `Timeout`, `Cancelled`, `Internal`.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    worktree_err {
        InvalidRequest { field: &'static str },
        NotARepository,
        NotFound,
        Collision,
        Dirty,
        NotFastForward,
        PathEscape,
        TooLarge { limit: u64 },
        Git,
        Io,
        Timeout,
        Cancelled,
        Internal
    }
);

pub use branch::BranchName;
pub use control::OperationControl;
pub use files::{
    EntryInfo, EntryKind, FileLimits, FileRead, Listing, LocalWorkspaceHandle, ReadWindow,
    WalkLimits, WorkspaceHandle, WorkspacePath,
};
pub use inspect::{
    DiffLimits, DiffOutput, DiffRequest, InspectRequest, Inspection, OutputSink, StatusEntry,
    WorkspaceStatus,
};
pub use location::{RepositoryPath, WorktreePath};
pub use port::{
    ApplyOutcome, ApplyRequest, CommitOutcome, PrepareOutcome, PrepareRequest, PreparedWorkspace,
    RemoveOutcome, RemoveRequest, RepositoryInfo, RevisionTarget, Workspace,
};
pub use revision::{CommitMessage, Revision};

mod branch;
mod control;
mod files;
mod inspect;
mod location;
mod port;
mod revision;

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests;
