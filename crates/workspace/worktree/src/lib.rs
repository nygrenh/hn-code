//! Validated worktree requests and open repository boundary.
#![forbid(unsafe_code)]

use base::BoxFuture;
use std::{
    fmt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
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
/// Validated Git-compatible local branch name.
pub struct BranchName(String);
impl BranchName {
    /// Validates a branch name for non-option argv use.
    ///
    /// # Errors
    /// Returns [`ErrorKind::InvalidRequest`] for empty, oversized, option-like, control-bearing,
    /// revision-ambiguous, or Git-forbidden names. No repository I/O occurs.
    ///
    /// # Panics
    /// This operation does not panic for arbitrary UTF-8 input.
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
    /// Returns the validated branch text.
    pub fn as_str(&self) -> &str {
        &self.0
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
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("BranchName").field(&self.0).finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
/// Validated isolated-worktree creation request.
pub struct WorktreeRequest {
    repository: PathBuf,
    destination: PathBuf,
    branch: BranchName,
    start_point: String,
}
impl WorktreeRequest {
    /// Creates a normalized absolute-path worktree request.
    ///
    /// # Errors
    /// Returns [`ErrorKind::InvalidRequest`] for non-normalized or non-absolute paths, identical
    /// repository and destination paths, or empty/option-like/control-bearing start points. This
    /// constructor performs no filesystem or Git I/O.
    ///
    /// # Panics
    /// This operation does not panic for path or revision input.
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
    /// Returns the source repository path.
    pub fn repository(&self) -> &Path {
        &self.repository
    }
    /// Returns the destination worktree path.
    pub fn destination(&self) -> &Path {
        &self.destination
    }
    /// Returns the branch to create.
    pub fn branch(&self) -> &BranchName {
        &self.branch
    }
    /// Returns the Git start point passed as one argv item.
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
/// Validated created-worktree identity.
pub struct Worktree {
    path: PathBuf,
    branch: BranchName,
}
impl Worktree {
    /// Creates a worktree identity from a normalized absolute path.
    ///
    /// # Errors
    /// Returns [`ErrorKind::InvalidRequest`] when `path` is not normalized and absolute.
    ///
    /// # Panics
    /// This operation does not panic for platform paths.
    pub fn new(path: PathBuf, branch: BranchName) -> Result<Self, Error> {
        if !normalized_absolute(&path) {
            return Err(worktree_err!(InvalidRequest, "worktree path is invalid"));
        }
        Ok(Self { path, branch })
    }
    /// Returns the worktree path.
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Returns the worktree branch.
    pub fn branch(&self) -> &BranchName {
        &self.branch
    }
}

/// Explicit deadline and cooperative cancellation for one Git operation.
#[derive(Clone, Debug)]
pub struct OperationControl {
    timeout: Duration,
    cancelled: Arc<AtomicBool>,
}
impl OperationControl {
    /// Creates operation control with a nonzero caller deadline.
    ///
    /// # Errors
    /// Returns [`ErrorKind::InvalidRequest`] when `timeout` is zero.
    ///
    /// # Panics
    /// This operation does not panic for duration values.
    pub fn new(timeout: Duration) -> Result<Self, Error> {
        if timeout.is_zero() {
            return Err(worktree_err!(
                InvalidRequest,
                "worktree operation timeout must be positive"
            ));
        }
        Ok(Self {
            timeout,
            cancelled: Arc::new(AtomicBool::new(false)),
        })
    }
    /// Requests cancellation. This operation is idempotent.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
    /// Returns the caller deadline duration.
    pub const fn timeout(&self) -> Duration {
        self.timeout
    }
    /// Reports whether cancellation was requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

/// Open object-safe boundary for isolated worktree lifecycle.
pub trait WorktreeManager: Send + Sync {
    /// Adapter-owned semantic error type.
    type Error: std::error::Error + Send + Sync + 'static;
    /// Creates an isolated worktree under an explicit deadline and cancellation signal.
    ///
    /// # Errors
    /// Returns semantic collision, Git, filesystem, timeout, cancellation, or cleanup errors.
    /// Creation is not transactional with branch creation: failure may leave a branch or a
    /// registered/destination worktree for explicit recovery. Implementations preserve sources.
    ///
    /// # Cancellation
    /// The deadline includes command spawn, execution, output drainage, and cleanup. Explicit
    /// cancellation terminates and drains a started Git child before return. Dropping the future
    /// requests kill-on-drop but cannot confirm drainage; await a result for cleanup confirmation.
    /// No blocking process work may run on an async executor worker and no task may detach.
    ///
    /// # Panics
    /// Implementations must not panic for request, Git, timeout, cancellation, or cleanup failures.
    fn create<'a>(
        &'a self,
        request: WorktreeRequest,
        control: OperationControl,
    ) -> BoxFuture<'a, Result<Worktree, Self::Error>>;
    /// Removes a clean worktree under explicit operation control.
    ///
    /// # Errors
    /// Missing paths, dirty worktrees, Git/IO failures, timeout, cancellation, and cleanup failures
    /// are semantic errors. Dirty worktrees are preserved. A Git failure may occur after partial
    /// metadata mutation and is not rolled back by this port.
    ///
    /// # Cancellation
    /// Deadline, cancellation, blocking, drainage, and drop behavior match [`Self::create`]. Status
    /// inspection completes before removal starts, so cancellation between them leaves the
    /// worktree intact.
    ///
    /// # Panics
    /// Implementations must not panic for path, Git, timeout, cancellation, or cleanup failures.
    fn remove<'a>(
        &'a self,
        repository: &'a Path,
        worktree: &'a Worktree,
        control: OperationControl,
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
        let branch = BranchName::try_from("tau/valid").expect("valid branch");
        assert_eq!(branch.as_ref(), "tau/valid");
        let branch_text: String = branch.into();
        assert_eq!(branch_text, "tau/valid");
        OperationControl::new(Duration::ZERO).expect_err("zero timeout");
        Worktree::new(
            PathBuf::from("relative"),
            BranchName::new("tau/worktree").expect("branch"),
        )
        .expect_err("relative worktree");
    }

    fn assert_send_sync<T: Send + Sync>() {}
    #[test]
    fn public_worktree_values_are_send_sync() {
        assert_send_sync::<OperationControl>();
        assert_send_sync::<WorktreeRequest>();
        assert_send_sync::<Worktree>();
    }
}
