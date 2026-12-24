//! Why a file request failed, as the script sees it.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use std::{error::Error as StdError, fmt};

/// Which Python exception a [`FileError`] becomes.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FileErrorKind {
    /// The path does not exist.
    NotFound,
    /// The path exists already.
    Exists,
    /// A folder was given where a file is needed.
    IsDirectory,
    /// A file was given where a folder is needed.
    NotDirectory,
    /// The path or change is not allowed.
    Permission,
    /// A move between the project and scratch.
    CrossDevice,
    /// A size, entry or quota limit.
    TooLarge,
    /// The content is not the text that was asked for.
    NotUtf8,
    /// Anything else, such as an I/O failure or a time limit.
    Other,
}

/// A failed file request. It is an answer to the script, which may catch it, and never ends
/// the turn, so it is separate from [`crate::Error`].
pub struct FileError {
    kind: FileErrorKind,
    text: String,
    source: Option<Box<dyn StdError + Send + Sync>>,
}

impl FileError {
    /// Creates an error whose `text` the script sees.
    pub fn new(kind: FileErrorKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
            source: None,
        }
    }

    /// Keeps the failure behind this one for logs.
    #[must_use]
    pub fn with_source(mut self, source: impl StdError + Send + Sync + 'static) -> Self {
        self.source = Some(Box::new(source));
        self
    }

    /// Returns the kind.
    pub const fn kind(&self) -> FileErrorKind {
        self.kind
    }

    /// Returns the text for the script.
    pub fn text(&self) -> &str {
        &self.text
    }
}

impl fmt::Display for FileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text)
    }
}

impl fmt::Debug for FileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FileError")
            .field("kind", &self.kind)
            .field("text", &self.text)
            .field("source", &self.source)
            .finish()
    }
}

impl StdError for FileError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.source
            .as_deref()
            .map(|source| source as &(dyn StdError + 'static))
    }
}
