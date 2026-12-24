//! File requests of a script and their answers.
//!
//! Both sides check these shapes. Whether a path may be read or changed is decided by the
//! master for every request; nothing here grants access.
use crate::prelude::*;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use std::fmt;

pub use tree::{FileKind, FileTree, TreeEntry, TreeFolder};

mod tree;

/// Longest path of a file request.
pub const MAX_FILE_PATH_BYTES: usize = 4096;
/// Longest text of a [`FileFailure`]; it may name two paths.
pub const MAX_FILE_FAILURE_BYTES: usize = 16 * 1024;
/// Most entries of one listing. Must equal `agent::MAX_TREE_ENTRIES`; the adapter checks it.
pub const MAX_TREE_ENTRIES: usize = 250_000;

/// A path as the script spells it: not empty, bounded and without NUL. Nothing else is checked.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct FilePath(String);

impl FilePath {
    /// # Errors
    /// [`ErrorKind::InvalidEncoding`] for an empty path or a NUL byte, [`ErrorKind::TooLarge`]
    /// above [`MAX_FILE_PATH_BYTES`].
    /// # Panics
    /// Does not panic.
    pub fn try_new(path: impl Into<String>) -> Result<Self, Error> {
        let path = path.into();
        if path.len() > MAX_FILE_PATH_BYTES {
            return Err(frame_err!(TooLarge, "file path is too long"));
        }
        if path.is_empty() || path.contains('\0') {
            return Err(frame_err!(InvalidEncoding, "file path is invalid"));
        }
        Ok(Self(path))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for FilePath {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Serialize for FilePath {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for FilePath {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::try_new(String::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

/// The folders a script sees, sent with the script.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FilesStart {
    /// Absolute; relative paths of the script start here.
    pub project_root: FilePath,
    /// Absolute.
    pub scratch_root: FilePath,
    pub access: FileAccess,
}

/// What the script may do with files. It shapes the errors of the helper only.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum FileAccess {
    ReadOnly,
    ScratchOnly,
    ReadWrite,
}

/// One file request; its shape follows what Python asks for, not what is allowed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum FileRequest {
    Read {
        path: FilePath,
        form: FileForm,
    },
    Stat {
        path: FilePath,
        links: Links,
    },
    List {
        path: FilePath,
    },
    Scan {
        path: FilePath,
        /// Levels below `path`, one for its own entries; `None` lists all.
        max_depth: Option<u32>,
        /// Whether linked folders are entered.
        links: Links,
    },
    Resolve {
        path: FilePath,
    },
    /// The effect of opening alone; reads and writes are requests of their own.
    Open {
        path: FilePath,
        mode: OpenMode,
    },
    Write {
        path: FilePath,
        data: FileData,
    },
    Append {
        path: FilePath,
        data: FileData,
    },
    WriteAt {
        path: FilePath,
        /// At most `i64::MAX`.
        offset: u64,
        data: FileData,
    },
    Mkdir {
        path: FilePath,
        parents: bool,
        exist_ok: bool,
    },
    Unlink {
        path: FilePath,
    },
    Rename {
        from: FilePath,
        to: FilePath,
    },
    Rmdir {
        path: FilePath,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum FileForm {
    Text,
    Bytes,
}

/// Whether symbolic links are followed or are entries themselves.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Links {
    Follow,
    Keep,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum OpenMode {
    /// The file must exist.
    Read,
    /// Creates the file or empties it.
    Truncate,
    /// Creates the file when missing and keeps its content.
    Append,
}

/// File content. Its form decides whether a write answers with characters or bytes.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub enum FileData {
    Text(String),
    Bytes(Vec<u8>),
}

impl fmt::Debug for FileData {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (form, len) = match self {
            Self::Text(text) => ("Text", text.len()),
            Self::Bytes(bytes) => ("Bytes", bytes.len()),
        };
        formatter.debug_struct(form).field("bytes", &len).finish()
    }
}

/// The value of an answered file request.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum FileValue {
    /// The content of a read, in the form it was asked for.
    Content(FileData),
    Stat(FileStat),
    /// Names of a folder's entries.
    Names(#[serde(deserialize_with = "tree::entries")] Vec<String>),
    Tree(FileTree),
    /// A resolved path.
    Path(FilePath),
    /// Characters of written text, or bytes.
    Written(u64),
    Done,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FileStat {
    pub kind: FileKind,
    /// Unix permission bits.
    pub permissions: u32,
    pub size: u64,
    /// Nanoseconds since the Unix epoch.
    pub modified_ns: i64,
}

/// A failed file request; the script can catch it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FileFailure {
    pub kind: FileFailureKind,
    /// At most [`MAX_FILE_FAILURE_BYTES`].
    pub text: String,
}

/// Which exception a [`FileFailure`] raises: `UnicodeDecodeError` for `NotUtf8`, else an `OSError`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum FileFailureKind {
    NotFound,
    Exists,
    IsDirectory,
    NotDirectory,
    Permission,
    CrossDevice,
    TooLarge,
    NotUtf8,
    Other,
}

pub(crate) fn validate_start(files: &FilesStart) -> Result<(), Error> {
    let absolute = |path: &FilePath| path.as_str().starts_with('/');
    if !absolute(&files.project_root)
        || !absolute(&files.scratch_root)
        || files.project_root == files.scratch_root
    {
        return Err(frame_err!(InvalidEncoding, "invalid script folders"));
    }
    Ok(())
}

pub(crate) fn validate_request(request: &FileRequest) -> Result<(), Error> {
    match request {
        FileRequest::WriteAt { offset, .. } if i64::try_from(*offset).is_err() => {
            Err(frame_err!(InvalidRange, "file offset is out of range"))
        }
        _ => Ok(()),
    }
}

pub(crate) fn validate_result(result: &Result<FileValue, FileFailure>) -> Result<(), Error> {
    match result {
        Ok(FileValue::Names(names)) => {
            if names.len() > MAX_TREE_ENTRIES {
                return Err(frame_err!(TooLarge, "a listing has too many entries"));
            }
            names.iter().try_for_each(|name| tree::validate_name(name))
        }
        Ok(FileValue::Tree(tree)) => tree.validate(),
        Ok(_) => Ok(()),
        Err(failure) if failure.text.len() > MAX_FILE_FAILURE_BYTES => {
            Err(frame_err!(TooLarge, "file failure text is too long"))
        }
        Err(_) => Ok(()),
    }
}
