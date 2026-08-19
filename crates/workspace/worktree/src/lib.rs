//! Validated worktree requests and open repository boundary.
#![forbid(unsafe_code)]

use base::BoxFuture;
use std::{
    fmt,
    path::{Path, PathBuf},
};

error_base::define_error!(
    Error,
    ErrorKind,
    worktree_err {
        InvalidRequest,
        Collision,
        Dirty,
        NotFound,
        Git,
        Io,
        Cancelled,
        Internal
    }
);

#[derive(Clone, Eq, Hash, PartialEq)]
pub struct BranchName(String);
impl BranchName {
    pub fn new(value: impl Into<String>) -> Result<Self, Error> {
        let value = value.into();
        if value.is_empty()
            || value.len() > 240
            || value.starts_with('-')
            || value.starts_with('/')
            || value.ends_with('/')
            || value.ends_with('.')
            || value.ends_with(".lock")
            || value.contains("//")
            || value.contains("..")
            || value.contains("@{")
            || value
                .bytes()
                .any(|byte| byte.is_ascii_control() || b" ~^:?*[\\".contains(&byte))
        {
            return Err(worktree_err!(InvalidRequest, "branch name is invalid"));
        }
        Ok(Self(value))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl fmt::Debug for BranchName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("BranchName").field(&self.0).finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorktreeRequest {
    repository: PathBuf,
    destination: PathBuf,
    branch: BranchName,
    start_point: String,
}
impl WorktreeRequest {
    pub fn new(
        repository: impl Into<PathBuf>,
        destination: impl Into<PathBuf>,
        branch: BranchName,
        start_point: impl Into<String>,
    ) -> Result<Self, Error> {
        let repository = repository.into();
        let destination = destination.into();
        let start_point = start_point.into();
        if !normalized_absolute(&repository)
            || !normalized_absolute(&destination)
            || !destination.is_absolute()
            || repository == destination
            || start_point.is_empty()
            || start_point.starts_with('-')
            || start_point.bytes().any(|byte| byte.is_ascii_control())
        {
            return Err(worktree_err!(InvalidRequest, "worktree request is invalid"));
        }
        Ok(Self {
            repository,
            destination,
            branch,
            start_point,
        })
    }
    pub fn repository(&self) -> &Path {
        &self.repository
    }
    pub fn destination(&self) -> &Path {
        &self.destination
    }
    pub fn branch(&self) -> &BranchName {
        &self.branch
    }
    pub fn start_point(&self) -> &str {
        &self.start_point
    }
}

fn normalized_absolute(path: &Path) -> bool {
    path.is_absolute()
        && path.components().all(|part| {
            matches!(
                part,
                std::path::Component::Prefix(_)
                    | std::path::Component::RootDir
                    | std::path::Component::Normal(_)
            )
        })
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Worktree {
    path: PathBuf,
    branch: BranchName,
}
impl Worktree {
    pub fn new(path: PathBuf, branch: BranchName) -> Self {
        Self { path, branch }
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn branch(&self) -> &BranchName {
        &self.branch
    }
}

pub trait WorktreeManager: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;
    /// Creates an isolated worktree. Cancellation may leave a registered worktree; implementations
    /// must return only after the child command is drained and attempt safe cleanup of new paths.
    fn create<'a>(
        &'a self,
        request: WorktreeRequest,
    ) -> BoxFuture<'a, Result<Worktree, Self::Error>>;
    /// Removes a clean worktree. Dirty worktrees are preserved and classified as conflicts.
    fn remove<'a>(
        &'a self,
        repository: &'a Path,
        worktree: &'a Worktree,
    ) -> BoxFuture<'a, Result<(), Self::Error>>;
}

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_option_like_and_revision_syntax_branches() {
        BranchName::new("-force").expect_err("option-like branch");
        BranchName::new("bad..branch").expect_err("revision syntax");
        BranchName::new("bad@{branch").expect_err("reflog syntax");
        BranchName::new("tau/valid").expect("valid branch");
    }
}
