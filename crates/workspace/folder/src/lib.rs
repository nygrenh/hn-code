//! The project folder: confined file access and change tracking.
//!
//! - [`ChangeTracker`] records the folder and reports which files changed since.
//!   It only reads the folder and its git data.
//! - [`WorkspaceHandle`] is blocking, confined file access for tools;
//!   [`LocalWorkspaceHandle`] implements it on the local filesystem.
//! - [`ScratchFolder`] is the session's own folder, which scripts may change directly.
//!
//! Error kinds: `InvalidRequest{field}`, `NotARepository`, `NotFound`, `Exists`,
//! `IsDirectory`, `NotDirectory`, `PathEscape`, `TooLarge{limit}`, `Changed`, `Git`, `Io`, `Timeout`, `Cancelled`, `Internal`.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    folder_err {
        InvalidRequest { field: &'static str },
        NotARepository,
        NotFound,
        Exists,
        IsDirectory,
        NotDirectory,
        PathEscape,
        TooLarge { limit: u64 },
        Changed,
        Git,
        Io,
        Timeout,
        Cancelled,
        Internal
    }
);

pub use control::OperationControl;
pub use files::{
    EntryInfo, EntryKind, FileLimits, FileRead, FileStamp, IgnoredFiles, Links, Listing,
    LocalWorkspaceHandle, ReadWindow, ScratchEntry, ScratchFolder, ScratchListing, ScratchPath,
    Tree, TreeEntry, TreeFolder, TreeLimits, WalkLimits, WorkspaceHandle, WorkspacePath,
    free_bytes,
};
pub use location::RepositoryPath;
pub use port::{ChangeKind, ChangeTracker, ChangedFile, Changes, Snapshot, TrackRequest};

mod control;
mod files;
mod location;
mod port;

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests;
