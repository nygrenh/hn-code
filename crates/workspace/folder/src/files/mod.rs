//! Confined, bounded file access to a project folder for tools.
use crate::prelude::*;

use std::{fmt, path::Path};

pub use limits::{IgnoredFiles, WalkLimits};
pub use local::LocalWorkspaceHandle;
pub use path::WorkspacePath;
pub use scratch::ScratchPath;
pub use stamp::FileStamp;

mod limits;
mod local;
mod path;
mod scratch;
mod stamp;
mod walk;

/// File access confined to one folder. Open and object-safe.
///
/// **Blocking.** Every method does synchronous filesystem I/O; async callers
/// run it on the blocking pool (`runtime_base::BlockingPool`). Calls take no
/// deadline: each is bounded by its size and entry limits.
///
/// Confinement: paths are [`WorkspacePath`]s, and every existing component is
/// resolved so a symlink may only lead to a target inside the root. Dangling
/// symlinks are refused. The session's folder lock makes the check race-free: no
/// writer runs while a reader holds it shared, and tools that write
/// hold it exclusive. Hard links are not detected.
pub trait WorkspaceHandle: Send + Sync {
    /// Returns the canonical root directory.
    fn root(&self) -> &Path;

    /// Returns this handle's bounds.
    fn limits(&self) -> FileLimits;

    /// Finds the path below the root that `path` names.
    ///
    /// A relative path is only validated. An absolute one is accepted when it lies in the
    /// root, by whichever links it gets there; its part below the root is not resolved.
    ///
    /// # Errors
    ///
    /// As [`WorkspacePath::new`]; also `PathEscape` for an absolute path outside the root,
    /// `NotFound` or `Io` when the root cannot be resolved. No side effects.
    fn locate(&self, path: &Path) -> Result<WorkspacePath, Error> {
        path::locate(self.root(), path)
    }

    /// Checks that `path` is a directory, following symlinks that stay inside the root.
    ///
    /// # Errors
    ///
    /// `PathEscape`, `NotFound`, `InvalidRequest{path}` for a non-directory, `Io`.
    /// No side effects.
    fn check_directory(&self, path: &WorkspacePath) -> Result<(), Error>;

    /// Reads a window of a regular file. The window is clamped to the read bound.
    ///
    /// # Errors
    ///
    /// `PathEscape`, `NotFound`, `InvalidRequest{path}` for a non-file, `Io`.
    /// No side effects.
    fn read(&self, path: &WorkspacePath, window: ReadWindow) -> Result<FileRead, Error>;

    /// Replaces or creates a regular file, creating missing parent directories.
    ///
    /// The bytes go to a temporary file in the same directory, which is synced
    /// and renamed over the target, so the file holds either its old or its new
    /// contents. An existing file keeps its permissions.
    ///
    /// # Errors
    ///
    /// `TooLarge{limit}` above the write bound, `PathEscape`, `InvalidRequest{path}`
    /// for the root or a directory, `Io`. A failure may leave created parent
    /// directories, and, if its own cleanup fails, the temporary file.
    fn write(&self, path: &WorkspacePath, contents: &[u8]) -> Result<(), Error>;

    /// Describes the entry at `path` without following a final symlink.
    ///
    /// # Errors
    ///
    /// `PathEscape` for an escaping parent, `Io`. Missing is `Ok(None)`.
    fn stat(&self, path: &WorkspacePath) -> Result<Option<EntryInfo>, Error>;

    /// Lists a directory tree: each directory's entries in name order, then its
    /// subdirectories, depth first. Directories at the depth bound are listed
    /// but not entered. Symlinks are reported, never followed; `.git` is skipped.
    ///
    /// [`IgnoredFiles::Skip`] leaves out what `.gitignore` files and
    /// `.git/info/exclude` ignore: such folders are not entered and nothing in
    /// them counts as an entry. A tracked file that a pattern ignores is left
    /// out too, because the git index is not read. Naming an ignored folder as
    /// `path` lists it.
    ///
    /// Rules come only from regular files inside the root. A project folder
    /// below its repository's top therefore misses the rules above it, and a
    /// linked worktree misses `info/exclude`. Global git rules are not read. An
    /// ignore file that is a symlink, unreadable or too large has no effect; an
    /// invalid line is passed over.
    ///
    /// The names read and the patterns checked are bounded too. A walk that
    /// reaches either bound ends early and reports itself truncated.
    ///
    /// # Errors
    ///
    /// `PathEscape`, `NotFound`, `InvalidRequest{path}` for a non-directory,
    /// `Io`. No side effects.
    fn walk(&self, path: &WorkspacePath, limits: WalkLimits) -> Result<Listing, Error>;

    /// Lists one directory, ignored entries included: [`Self::walk`] with depth 1.
    ///
    /// # Errors
    ///
    /// As [`Self::walk`].
    fn list(&self, path: &WorkspacePath, max_entries: usize) -> Result<Listing, Error> {
        self.walk(path, WalkLimits::new(max_entries, 1, IgnoredFiles::Include))
    }
}

/// Read and write bounds of a [`WorkspaceHandle`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileLimits {
    max_read_bytes: u64,
    max_write_bytes: u64,
}

impl FileLimits {
    /// 4 MiB reads and writes.
    pub const DEFAULT: Self = Self {
        max_read_bytes: 4 * 1024 * 1024,
        max_write_bytes: 4 * 1024 * 1024,
    };

    /// Creates bounds.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] on `file_limits` when a bound is zero.
    pub fn new(max_read_bytes: u64, max_write_bytes: u64) -> Result<Self, Error> {
        if max_read_bytes == 0 || max_write_bytes == 0 {
            return Err(folder_err!(
                InvalidRequest {
                    field: "file_limits"
                },
                "file limits must be positive"
            ));
        }
        Ok(Self {
            max_read_bytes,
            max_write_bytes,
        })
    }

    /// Returns the most bytes one read returns.
    pub const fn max_read_bytes(&self) -> u64 {
        self.max_read_bytes
    }

    /// Returns the largest file one write accepts.
    pub const fn max_write_bytes(&self) -> u64 {
        self.max_write_bytes
    }
}

impl Default for FileLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// A byte window of a file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadWindow {
    offset: u64,
    max_bytes: u64,
}

impl ReadWindow {
    /// The window of at most `max_bytes` starting at `offset`.
    pub const fn new(offset: u64, max_bytes: u64) -> Self {
        Self { offset, max_bytes }
    }

    /// The first `max_bytes` bytes.
    pub const fn head(max_bytes: u64) -> Self {
        Self::new(0, max_bytes)
    }

    /// Returns the start offset.
    pub const fn offset(&self) -> u64 {
        self.offset
    }

    /// Returns the requested length.
    pub const fn max_bytes(&self) -> u64 {
        self.max_bytes
    }
}

/// The bytes of one bounded read.
#[derive(Clone, Eq, PartialEq)]
pub struct FileRead {
    bytes: Vec<u8>,
    offset: u64,
    file_size: u64,
}

impl FileRead {
    pub(crate) const fn new(bytes: Vec<u8>, offset: u64, file_size: u64) -> Self {
        Self {
            bytes,
            offset,
            file_size,
        }
    }

    /// Returns the bytes read.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Consumes the read into its bytes.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// Returns where the bytes start in the file.
    pub const fn offset(&self) -> u64 {
        self.offset
    }

    /// Returns the file size at the time of the read.
    pub const fn file_size(&self) -> u64 {
        self.file_size
    }

    /// Returns whether the file continues past the bytes read.
    pub fn is_truncated(&self) -> bool {
        self.offset.saturating_add(self.bytes.len() as u64) < self.file_size
    }
}

impl fmt::Debug for FileRead {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FileRead")
            .field("bytes", &self.bytes.len())
            .field("offset", &self.offset)
            .field("file_size", &self.file_size)
            .finish()
    }
}

/// The type of a directory entry.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum EntryKind {
    /// A regular file.
    File,
    /// A directory.
    Directory,
    /// A symbolic link (never followed by a walk).
    Symlink,
    /// Anything else (socket, device, fifo).
    Other,
}

/// One entry of a walk or stat.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EntryInfo {
    path: WorkspacePath,
    kind: EntryKind,
    size: u64,
}

impl EntryInfo {
    pub(crate) fn from_metadata(path: WorkspacePath, metadata: &std::fs::Metadata) -> Self {
        let file_type = metadata.file_type();
        let kind = if file_type.is_symlink() {
            EntryKind::Symlink
        } else if file_type.is_dir() {
            EntryKind::Directory
        } else if file_type.is_file() {
            EntryKind::File
        } else {
            EntryKind::Other
        };
        Self {
            path,
            kind,
            size: metadata.len(),
        }
    }

    /// Returns the path relative to the root.
    pub const fn path(&self) -> &WorkspacePath {
        &self.path
    }

    /// Returns the entry type.
    pub const fn kind(&self) -> EntryKind {
        self.kind
    }

    /// Returns the size in bytes (of the link itself for a symlink).
    pub const fn size(&self) -> u64 {
        self.size
    }
}

/// The entries of a walk.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Listing {
    entries: Vec<EntryInfo>,
    truncated: bool,
}

impl Listing {
    /// Returns the entries in walk order.
    pub fn entries(&self) -> &[EntryInfo] {
        &self.entries
    }

    /// Returns whether an entry or work bound left entries out.
    pub const fn is_truncated(&self) -> bool {
        self.truncated
    }
}
