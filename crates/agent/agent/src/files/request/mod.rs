//! What a script asks of its files.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use folder::ScratchPath;
use std::fmt;

use super::FilePlace;

/// One request. Opening a file for reading is a [`Self::Stat`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FileRequest {
    /// Reads a whole file.
    Read {
        /// The file.
        place: FilePlace,
        /// How the script wants its content.
        form: FileForm,
    },
    /// Describes one entry.
    Stat {
        /// The entry.
        place: FilePlace,
        /// Whether a link at the end of the path is followed.
        links: Links,
    },
    /// Names the entries of one folder.
    List {
        /// The folder.
        place: FilePlace,
    },
    /// Lists a folder and what is below it.
    Scan(ScanRequest),
    /// Resolves every link of a path.
    Resolve {
        /// The path; its last component may be missing.
        place: FilePlace,
    },
    /// Changes the scratch folder.
    Change(ScratchChange),
}

/// How a file's content is given.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FileForm {
    /// As text; the file must be UTF-8.
    Text,
    /// As bytes.
    Bytes,
}

/// What happens to symbolic links.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Links {
    /// Their target is used.
    Follow,
    /// They are entries themselves.
    Keep,
}

/// Lists a folder tree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScanRequest {
    /// The folder to start from.
    pub place: FilePlace,
    /// Levels below it to list, one for its own entries; `None` lists all.
    pub max_depth: Option<u32>,
    /// Whether linked folders are entered.
    pub links: Links,
}

/// A change of the scratch folder.
///
/// It holds a [`ScratchPath`], so no value of it can name a project file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScratchChange {
    /// Creates or replaces a file, with its missing parent folders.
    Write {
        /// The file.
        path: ScratchPath,
        /// Its whole content.
        data: FileData,
    },
    /// Adds to the end of a file, creating it when missing.
    Append {
        /// The file.
        path: ScratchPath,
        /// What to add.
        data: FileData,
    },
    /// Overwrites part of an existing file.
    WriteAt {
        /// The file.
        path: ScratchPath,
        /// Where the bytes go.
        offset: u64,
        /// What replaces the bytes there.
        data: FileData,
    },
    /// Creates a folder.
    MakeFolder {
        /// The folder.
        path: ScratchPath,
        /// Whether missing parents are created too.
        parents: bool,
        /// Whether an existing folder is fine.
        exist_ok: bool,
    },
    /// Removes a file or link.
    RemoveFile {
        /// The file.
        path: ScratchPath,
    },
    /// Removes an empty folder.
    RemoveFolder {
        /// The folder.
        path: ScratchPath,
    },
    /// Moves a file or folder, replacing a file at `to`.
    Rename {
        /// The present path.
        from: ScratchPath,
        /// The new path.
        to: ScratchPath,
    },
}

/// File content a script wrote.
#[derive(Clone, Eq, PartialEq)]
pub enum FileData {
    /// Text; a write answers with its characters.
    Text(String),
    /// Bytes; a write answers with their number.
    Bytes(Vec<u8>),
}

impl FileData {
    /// Returns the bytes that go to the file.
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::Bytes(bytes) => bytes,
        }
    }

    /// Returns what Python reports as written: characters of text, or bytes.
    pub fn written(&self) -> u64 {
        match self {
            Self::Text(text) => text.chars().count() as u64,
            Self::Bytes(bytes) => bytes.len() as u64,
        }
    }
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
