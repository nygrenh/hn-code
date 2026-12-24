//! Confined, bounded file access to a project folder for tools.
use crate::prelude::*;

use crate::OperationControl;
use std::{
    fmt,
    fs::{FileType, Metadata},
    path::Path,
};

pub use limits::{IgnoredFiles, WalkLimits};
pub use local::LocalWorkspaceHandle;
pub use path::WorkspacePath;
pub use scratch::{ScratchEntry, ScratchFolder, ScratchListing, ScratchPath};
pub use space::free_bytes;
pub use stamp::FileStamp;
pub use tree::{Tree, TreeEntry, TreeFolder, TreeLimits};

mod beneath;
mod confined;
mod limits;
mod local;
mod path;
mod scratch;
mod space;
mod stamp;
mod tree;
mod walk;

/// File access confined to one folder. Open and object-safe.
///
/// **Blocking.** Every method does synchronous filesystem I/O; async callers
/// run it on the blocking pool (`runtime_base::BlockingPool`). Calls take no
/// deadline, except [`Self::tree`]: each is bounded by its size and entry limits.
///
/// Confinement: paths are [`WorkspacePath`]s, and every existing component is
/// resolved so a symlink may only lead to a target inside the root. Dangling
/// symlinks are refused. The check and the operation are two steps. Tools hold the session's
/// folder lock, shared to read and exclusive to write, so that no other tool swaps a link in
/// between. Scripts read without that lock on purpose: a write replaces its file in one step,
/// so they never see half of one, but a running command can change what they read. Hard links
/// are not detected.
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
        WorkspacePath::located(self.root(), path)
    }

    /// Checks that `path` is a directory, following symlinks that stay inside the root.
    ///
    /// # Errors
    ///
    /// `PathEscape`, `NotFound`, `NotDirectory`, `Io`. No side effects.
    fn check_directory(&self, path: &WorkspacePath) -> Result<(), Error>;

    /// Reads a window of a regular file. The window is clamped to the read bound.
    ///
    /// # Errors
    ///
    /// `PathEscape`, `NotFound`, `IsDirectory`, `InvalidRequest{path}` for anything else that
    /// is not a file, `Io`. No side effects.
    fn read(&self, path: &WorkspacePath, window: ReadWindow) -> Result<FileRead, Error>;

    /// Reads a whole regular file of at most `limit` bytes, which replaces the read bound.
    ///
    /// # Errors
    ///
    /// As [`Self::read`]; also `TooLarge{limit}` for a larger file.
    fn read_whole(&self, path: &WorkspacePath, limit: u64) -> Result<FileRead, Error>;

    /// Replaces or creates a regular file, creating missing parent directories.
    ///
    /// The bytes go to a temporary file in the same directory, which is synced
    /// and renamed over the target, so the file holds either its old or its new
    /// contents. An existing file keeps its permissions. Returns the stamp of the new file.
    ///
    /// # Errors
    ///
    /// `TooLarge{limit}` above the write bound, `PathEscape`, `IsDirectory`, `Io`. A failure may leave created parent
    /// directories, and, if its own cleanup fails, the temporary file.
    fn write(&self, path: &WorkspacePath, contents: &[u8]) -> Result<FileStamp, Error>;

    /// Describes the entry at `path` without following a final symlink.
    ///
    /// # Errors
    ///
    /// `PathEscape` for an escaping parent, `Io`. Missing is `Ok(None)`.
    fn stat(&self, path: &WorkspacePath) -> Result<Option<EntryInfo>, Error>;

    /// Returns the metadata of the entry at `path`, or of its target with [`Links::Follow`].
    ///
    /// # Errors
    ///
    /// `PathEscape`, `NotFound`, `Io`. No side effects.
    fn metadata(&self, path: &WorkspacePath, links: Links) -> Result<Metadata, Error>;

    /// Returns the path without links that `path` leads to; its end may be missing.
    ///
    /// # Errors
    ///
    /// `PathEscape`, `Io`. No side effects.
    fn real_path(&self, path: &WorkspacePath) -> Result<WorkspacePath, Error>;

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
    /// `PathEscape`, `NotFound`, `NotDirectory`, `Io`. No side effects.
    fn walk(&self, path: &WorkspacePath, limits: WalkLimits) -> Result<Listing, Error>;

    /// Lists a directory tree completely, entries that git ignores included.
    ///
    /// `.git` and hidden data are left out. A linked folder is entered only when
    /// `limits` follows links, it lies in the root, and it does not lead back up. A
    /// folder below `path` that cannot be opened is an entry but is not entered.
    ///
    /// # Errors
    ///
    /// `PathEscape`, `NotFound`, `NotDirectory`, `Io`; `TooLarge{limit}`, `Timeout` or
    /// `Cancelled` in place of a partial list. No side effects.
    fn tree(
        &self,
        path: &WorkspacePath,
        limits: TreeLimits,
        control: &OperationControl,
    ) -> Result<Tree, Error>;

    /// Lists one directory, ignored entries included: [`Self::walk`] with depth 1.
    ///
    /// # Errors
    ///
    /// As [`Self::walk`].
    fn list(&self, path: &WorkspacePath, max_entries: usize) -> Result<Listing, Error> {
        self.walk(path, WalkLimits::new(max_entries, 1, IgnoredFiles::Include))
    }
}

/// What happens to symbolic links.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Links {
    /// Their target is used.
    Follow,
    /// They are entries themselves.
    Keep,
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
    stamp: FileStamp,
}

impl FileRead {
    pub(crate) fn new(bytes: Vec<u8>, offset: u64, metadata: &Metadata) -> Self {
        Self {
            bytes,
            offset,
            stamp: FileStamp::from(metadata),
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
        self.stamp.size()
    }

    /// Returns the stamp the file had when it was opened.
    pub const fn stamp(&self) -> &FileStamp {
        &self.stamp
    }

    /// Returns whether the file continues past the bytes read.
    pub fn is_truncated(&self) -> bool {
        self.offset.saturating_add(self.bytes.len() as u64) < self.file_size()
    }
}

impl fmt::Debug for FileRead {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FileRead")
            .field("bytes", &self.bytes.len())
            .field("offset", &self.offset)
            .field("file_size", &self.file_size())
            .finish()
    }
}

/// The type of a directory entry.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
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

impl From<FileType> for EntryKind {
    fn from(file_type: FileType) -> Self {
        if file_type.is_symlink() {
            Self::Symlink
        } else if file_type.is_dir() {
            Self::Directory
        } else if file_type.is_file() {
            Self::File
        } else {
            Self::Other
        }
    }
}

impl From<&Metadata> for EntryKind {
    fn from(metadata: &Metadata) -> Self {
        metadata.file_type().into()
    }
}

/// One entry of a walk or stat.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EntryInfo {
    path: WorkspacePath,
    kind: EntryKind,
    size: u64,
}

impl EntryInfo {
    pub(crate) fn from_metadata(path: WorkspacePath, metadata: &Metadata) -> Self {
        Self {
            path,
            kind: metadata.into(),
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
