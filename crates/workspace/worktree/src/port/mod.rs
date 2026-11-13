//! The `Workspace` port.
use crate::prelude::*;

use crate::{
    CommitMessage, InspectRequest, Inspection, OperationControl, OutputSink, RepositoryPath,
    Revision, WorktreePath,
};
use base::BoxFuture;

pub use requests::{
    ApplyOutcome, ApplyRequest, CommitOutcome, PrepareOutcome, PrepareRequest, PreparedWorkspace,
    RemoveOutcome, RemoveRequest, RepositoryInfo, RevisionTarget,
};

mod requests;

/// Git operations on a project repository and its per-session worktrees.
///
/// Open and object-safe: the master holds a `dyn Workspace`. Locking is the
/// caller's: `prepare`, `apply` and `remove` run under `repo(project)`;
/// `commit` under `worktree` exclusive; `inspect` under `worktree` shared.
///
/// Every call honours its [`OperationControl`] for its whole duration:
/// - On deadline expiry it returns [`ErrorKind::Timeout`]; on cancellation
///   [`ErrorKind::Cancelled`]. A running git child is killed with its process
///   group and reaped before the call returns. Nothing is detached.
/// - Dropping the future kills the child (kill-on-drop) but cannot confirm the
///   reap; await the result when cleanup must be confirmed.
/// - Git runs as async child processes; no call blocks an executor worker.
/// - Git runs non-interactively (no prompts, no pager, no editor). Repository
///   hooks run as configured: they are the project's code.
///
/// No method retries. Each call states what a failure may leave behind; a
/// retry of `prepare`, `apply` and `remove` converges from any such state.
pub trait Workspace: Send + Sync {
    /// Checks that `path` is the top level of a git working tree.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotARepository`] when `path` is not a repository or is a
    /// subdirectory of one; `Git`, `Io`, `Timeout`, `Cancelled`. Read-only.
    fn probe<'a>(
        &'a self,
        path: &'a RepositoryPath,
        control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<RepositoryInfo, Error>>;

    /// Creates the session worktree, or re-attaches it. Idempotent.
    ///
    /// - Branch missing: creates the branch at the base and the worktree.
    /// - Branch present, worktree registered on it: returns `Existing`.
    /// - Branch present, worktree missing: adds the worktree (`Reattached`);
    ///   commits on the branch are kept.
    ///
    /// # Errors
    ///
    /// - `NotARepository` for the repository; `NotFound` when the base commit
    ///   does not exist.
    /// - `Collision` when the path holds anything else or the branch is checked
    ///   out elsewhere. Nothing is touched.
    /// - `Git`, `Io`, `Timeout`, `Cancelled`. A failure may leave the branch, or
    ///   a half-created registered worktree; a retry removes and re-adds it.
    fn prepare<'a>(
        &'a self,
        request: &'a PrepareRequest,
        control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<PreparedWorkspace, Error>>;

    /// Reads HEAD, the status and optionally the diff against a base.
    ///
    /// A diff larger than its inline bound is streamed into `sink`, up to its
    /// total bound. Untracked files appear in the status, not in the diff.
    ///
    /// # Errors
    ///
    /// `NotFound` when the worktree is missing, `Git`, `Io`, `Timeout`,
    /// `Cancelled`, or the sink's error. Read-only apart from the sink, which
    /// may hold a partial diff after a failure. Uses no optional git locks.
    fn inspect<'a>(
        &'a self,
        request: &'a InspectRequest,
        sink: &'a mut dyn OutputSink,
        control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<Inspection, Error>>;

    /// Stages every change (`add --all`) and commits it.
    ///
    /// # Errors
    ///
    /// `NotFound` when the worktree is missing; `Git` when a hook or git
    /// refuses; `Io`, `Timeout`, `Cancelled`. A failure after staging leaves
    /// the changes staged; a failure during `commit` may leave the commit
    /// created. Files are never discarded. Compare HEAD before retrying.
    fn commit<'a>(
        &'a self,
        worktree: &'a WorktreePath,
        message: &'a CommitMessage,
        control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<CommitOutcome, Error>>;

    /// Fast-forwards `target` to the revision. Idempotent.
    ///
    /// When the target is checked out in a working tree, that tree must be
    /// clean and is updated with `merge --ff-only`; otherwise the ref moves
    /// with a compare-and-swap `update-ref`. Files are never reset or forced.
    ///
    /// # Errors
    ///
    /// - `NotFound` for a missing target branch or revision.
    /// - `NotFastForward` when the target has diverged; `Dirty` when its
    ///   checkout has changes. Nothing is touched.
    /// - `Git`, `Io`, `Timeout`, `Cancelled`. The ref update is atomic; a hook
    ///   failing after the move still leaves the move, which a retry reports as
    ///   `AlreadyApplied`.
    fn apply<'a>(
        &'a self,
        request: &'a ApplyRequest,
        control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<ApplyOutcome, Error>>;

    /// Resolves a worktree HEAD or a branch tip to a full commit hash.
    ///
    /// # Errors
    ///
    /// `NotFound` for a missing worktree, branch or commit; `Git`, `Io`,
    /// `Timeout`, `Cancelled`. Read-only.
    fn revision<'a>(
        &'a self,
        target: &'a RevisionTarget,
        control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<Revision, Error>>;

    /// Removes the worktree (forced, even when dirty or locked), prunes stale
    /// worktree metadata and deletes the branch. Idempotent: a missing
    /// worktree or branch is not an error. An unregistered directory at the
    /// worktree path is left in place for the caller's session-dir cleanup.
    ///
    /// # Errors
    ///
    /// `NotARepository`, `Git`, `Io`, `Timeout`, `Cancelled`. Steps run in
    /// order (worktree, prune, branch); a failure leaves the later steps
    /// undone and a retry finishes them.
    fn remove<'a>(
        &'a self,
        request: &'a RemoveRequest,
        control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<RemoveOutcome, Error>>;
}

const _: () = {
    const fn assert_send_sync<T: ?Sized + Send + Sync>() {}
    assert_send_sync::<dyn Workspace>();
};
