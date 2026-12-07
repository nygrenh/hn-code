//! Validated git branch names and the session branch rule.
use crate::prelude::*;

use id_base::SessionId;
use std::fmt;

const MAX_BRANCH_BYTES: usize = 240;
const MAX_SLUG_BYTES: usize = 48;

/// A git local branch name that is safe as one non-option argv item.
#[derive(Clone, Eq, Hash, PartialEq)]
pub struct BranchName(String);

impl BranchName {
    /// Validates a branch name.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] on `branch` for empty, oversized,
    /// option-like, control-bearing, revision-ambiguous or git-forbidden names.
    /// No side effects.
    pub fn new(value: impl Into<String>) -> Result<Self, Error> {
        let value = value.into();
        if value.is_empty()
            || value.len() > MAX_BRANCH_BYTES
            || value.starts_with(['-', '/', '.'])
            || value.ends_with(['/', '.'])
            || value.ends_with(".lock")
            || value.contains("//")
            || value.contains("/.")
            || value.contains("..")
            || value.contains("@{")
            || value == "@"
            || value
                .bytes()
                .any(|byte| byte.is_ascii_control() || b" ~^:?*[\\".contains(&byte))
        {
            return Err(worktree_err!(
                InvalidRequest { field: "branch" },
                "branch name is invalid"
            ));
        }
        Ok(Self(value))
    }

    /// Returns the session branch `hn-code/<project-slug>/<session-id>`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] on `project_slug` unless it is 1 to
    /// 48 bytes of lowercase ASCII letters, digits and `-`. No side effects.
    pub fn for_session(project_slug: &str, session: SessionId) -> Result<Self, Error> {
        if project_slug.is_empty()
            || project_slug.len() > MAX_SLUG_BYTES
            || !project_slug
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return Err(worktree_err!(
                InvalidRequest {
                    field: "project_slug"
                },
                "project slug is invalid"
            ));
        }
        Self::new(format!("hn-code/{project_slug}/{session}"))
    }

    /// Returns the branch text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns the full ref name `refs/heads/<branch>`.
    pub fn to_ref(&self) -> String {
        format!("refs/heads/{}", self.0)
    }
}

impl AsRef<str> for BranchName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for BranchName {
    type Error = Error;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<&str> for BranchName {
    type Error = Error;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<BranchName> for String {
    fn from(value: BranchName) -> Self {
        value.0
    }
}

impl fmt::Debug for BranchName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("BranchName").field(&self.0).finish()
    }
}

impl fmt::Display for BranchName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}
