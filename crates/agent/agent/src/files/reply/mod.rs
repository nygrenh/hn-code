//! What a file request answers.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use std::fmt;

/// Most entries of one listing.
pub const MAX_TREE_ENTRIES: usize = 250_000;

/// The answer to one [`super::FileRequest`].
#[derive(Clone, Eq, PartialEq)]
pub enum FileReply {
    /// Content read as text.
    Text(String),
    /// Content read as bytes.
    Bytes(Vec<u8>),
    /// One entry.
    Stat(FileStat),
    /// Names of a folder's entries.
    Names(Vec<String>),
    /// A folder tree.
    Tree(FileTree),
    /// A resolved path, as the script spells it.
    Path(String),
    /// Characters or bytes written; see [`super::FileData::written`].
    Written(u64),
    /// A change without a value.
    Done,
}

impl fmt::Debug for FileReply {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut sized = |name: &str, field: &str, len: usize| {
            formatter.debug_struct(name).field(field, &len).finish()
        };
        match self {
            Self::Text(text) => sized("Text", "bytes", text.len()),
            Self::Bytes(bytes) => sized("Bytes", "bytes", bytes.len()),
            Self::Names(names) => sized("Names", "names", names.len()),
            Self::Tree(tree) => sized("Tree", "entries", tree.entries()),
            Self::Stat(stat) => formatter.debug_tuple("Stat").field(stat).finish(),
            Self::Path(path) => formatter.debug_tuple("Path").field(path).finish(),
            Self::Written(count) => formatter.debug_tuple("Written").field(count).finish(),
            Self::Done => formatter.write_str("Done"),
        }
    }
}

/// The type of an entry.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FileKind {
    /// A regular file.
    File,
    /// A folder.
    Folder,
    /// A symbolic link that was not followed.
    Symlink,
    /// Anything else, such as a socket.
    Other,
}

/// What a stat reports.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileStat {
    /// The type.
    pub kind: FileKind,
    /// Unix permission bits; made up where the system has none.
    pub permissions: u32,
    /// Size in bytes.
    pub size: u64,
    /// Last change of the content, in nanoseconds since the Unix epoch.
    pub modified_ns: i64,
}

/// A listed tree, grouped by folder so that each parent path is held once.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FileTree {
    /// The folders that were entered, the scanned one first and parents before children.
    pub folders: Vec<TreeFolder>,
}

impl FileTree {
    /// Returns the number of entries in all folders.
    pub fn entries(&self) -> usize {
        self.folders.iter().map(|folder| folder.entries.len()).sum()
    }
}

/// One entered folder of a [`FileTree`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TreeFolder {
    /// `/`-separated path relative to the scanned folder; empty for that folder.
    pub path: String,
    /// Its entries.
    pub entries: Vec<TreeEntry>,
}

/// One entry of a [`TreeFolder`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreeEntry {
    /// The name, without a separator.
    pub name: String,
    /// The type, of the target when the entry is a link that leads somewhere.
    pub kind: FileKind,
    /// Whether the entry itself is a symbolic link.
    pub is_link: bool,
}

/// What one script did with files. Counters saturate.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FileCounts {
    /// Files read whole.
    pub files_read: u64,
    /// Bytes of those files.
    pub bytes_read: u64,
    /// Listings of a folder or a tree.
    pub listings: u64,
    /// Changes of the scratch folder.
    pub scratch_writes: u64,
    /// Bytes written there.
    pub scratch_bytes: u64,
}
