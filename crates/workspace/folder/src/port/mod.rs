//! The `ChangeTracker` port: which files of a project folder changed between two moments.
use crate::prelude::*;

use std::path::{Path, PathBuf};

use crate::{OperationControl, RepositoryPath};
use base::BoxFuture;

/// The folder to track and where the tracker keeps its own files.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrackRequest {
    folder: RepositoryPath,
    scratch: PathBuf,
    exclude: Option<PathBuf>,
}

impl TrackRequest {
    /// Tracks `folder`, keeping snapshot files in `scratch`.
    pub fn new(folder: RepositoryPath, scratch: PathBuf) -> Self {
        Self {
            folder,
            scratch,
            exclude: None,
        }
    }

    /// Leaves `path` out when it lies inside the folder.
    #[must_use]
    pub fn excluding(mut self, path: PathBuf) -> Self {
        self.exclude = Some(path);
        self
    }

    /// Returns the tracked folder.
    pub const fn folder(&self) -> &RepositoryPath {
        &self.folder
    }

    /// Returns the tracker's directory, which the caller owns and removes.
    pub fn scratch(&self) -> &Path {
        &self.scratch
    }

    /// Returns the path left out.
    pub fn exclude(&self) -> Option<&Path> {
        self.exclude.as_deref()
    }
}

/// The folder's contents at one moment, as the tracker names them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Snapshot(String);

impl Snapshot {
    /// Wraps a tracker's name for a snapshot.
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// Returns the name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// How one file differs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChangeKind {
    /// The file is new.
    Added,
    /// The contents or mode differ.
    Modified,
    /// The file is gone.
    Deleted,
}

/// One changed file; a rename is a deletion and an addition.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChangedFile {
    /// Path relative to the folder (lossy for non-UTF-8).
    pub path: String,
    /// Kind of change.
    pub change: ChangeKind,
    /// Inserted lines; zero for binary files.
    pub insertions: u32,
    /// Deleted lines; zero for binary files.
    pub deletions: u32,
}

/// What differs from a snapshot.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Changes {
    /// Changed files in path order.
    pub files: Vec<ChangedFile>,
    /// Unified diff, cut at the tracker's bound.
    pub patch: Vec<u8>,
}

/// Records a project folder and reports what changed since.
///
/// Open and object-safe: the master holds a `dyn ChangeTracker`. Tracked and untracked
/// files count; ignored ones do not. The folder, its git index, refs, stash and object
/// database are only read: everything written goes to the request's scratch directory.
///
/// Calls honour their [`OperationControl`]: `Timeout` and `Cancelled` kill and reap
/// the running child, nothing is detached and nothing retries.
pub trait ChangeTracker: Send + Sync {
    /// Records the folder now, replacing what the scratch directory held.
    ///
    /// # Errors
    ///
    /// `NotARepository`, `Git`, `Io`, `Timeout`, `Cancelled`. A failure may leave
    /// files in the scratch directory.
    fn snapshot<'a>(
        &'a self,
        request: &'a TrackRequest,
        control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<Snapshot, Error>>;

    /// Compares the folder with `before`, taken with the same request.
    ///
    /// # Errors
    ///
    /// As [`Self::snapshot`].
    fn changes<'a>(
        &'a self,
        request: &'a TrackRequest,
        before: &'a Snapshot,
        control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<Changes, Error>>;
}

const _: () = {
    const fn assert_send_sync<T: ?Sized + Send + Sync>() {}
    assert_send_sync::<dyn ChangeTracker>();
};
