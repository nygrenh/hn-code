//! Commit hashes and commit messages.
use crate::prelude::*;

use std::fmt;

const MAX_COMMIT_MESSAGE_BYTES: usize = 4096;

/// A full lowercase git commit hash: 40 (SHA-1) or 64 (SHA-256) hex digits.
#[derive(Clone, Eq, Hash, PartialEq)]
pub struct Revision(String);

impl Revision {
    /// Validates a full commit hash.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] on `revision` unless `value` is 40
    /// or 64 lowercase hex digits. Abbreviations and ref names are refused.
    pub fn new(value: impl Into<String>) -> Result<Self, Error> {
        let value = value.into();
        if !matches!(value.len(), 40 | 64)
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(worktree_err!(
                InvalidRequest { field: "revision" },
                "revision is not a full commit hash"
            ));
        }
        Ok(Self(value))
    }

    /// Returns the hash text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for Revision {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Revision {
    type Error = Error;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<&str> for Revision {
    type Error = Error;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<Revision> for String {
    fn from(value: Revision) -> Self {
        value.0
    }
}

impl fmt::Debug for Revision {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("Revision").field(&self.0).finish()
    }
}

impl fmt::Display for Revision {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A commit message: non-blank, at most 4 KiB, no NUL.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct CommitMessage(String);

impl CommitMessage {
    /// Validates a commit message.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] on `message` for a blank, oversized
    /// or NUL-bearing message. No side effects.
    pub fn new(value: impl Into<String>) -> Result<Self, Error> {
        let value = value.into();
        if value.trim().is_empty() || value.len() > MAX_COMMIT_MESSAGE_BYTES || value.contains('\0')
        {
            return Err(worktree_err!(
                InvalidRequest { field: "message" },
                "commit message is invalid"
            ));
        }
        Ok(Self(value))
    }

    /// Returns the message text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for CommitMessage {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CommitMessage {
    type Error = Error;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<CommitMessage> for String {
    fn from(value: CommitMessage) -> Self {
        value.0
    }
}
