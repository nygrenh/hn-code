//! Non-interactive Git worktree adapter.
#![forbid(unsafe_code)]

use base::BoxFuture;
use std::{ffi::OsString, path::Path};
use tokio::process::Command;
use worktree::{Worktree, WorktreeManager, WorktreeRequest};

error_base::define_error!(
    Error,
    ErrorKind,
    worktree_git_err {
        Collision,
        Dirty,
        NotFound,
        Spawn,
        Git,
        Io,
        Internal
    }
);

const MAX_GIT_OUTPUT: usize = 64 * 1024;

#[derive(Clone, Debug)]
/// Git-backed worktree manager using non-interactive argv invocations.
pub struct GitWorktreeManager {
    git: OsString,
}
impl Default for GitWorktreeManager {
    fn default() -> Self {
        Self {
            git: OsString::from("git"),
        }
    }
}
impl GitWorktreeManager {
    /// Selects the Git executable used by the adapter.
    pub fn new(git: impl Into<OsString>) -> Self {
        Self { git: git.into() }
    }
}

impl WorktreeManager for GitWorktreeManager {
    type Error = Error;
    fn create<'a>(&'a self, request: WorktreeRequest) -> BoxFuture<'a, Result<Worktree, Error>> {
        Box::pin(async move {
            if tokio::fs::try_exists(request.destination())
                .await
                .map_err(io_error)?
            {
                return Err(worktree_git_err!(
                    Collision,
                    "worktree destination already exists"
                ));
            }
            let arguments = vec![
                OsString::from("worktree"),
                OsString::from("add"),
                OsString::from("-b"),
                OsString::from(request.branch().as_str()),
                request.destination().as_os_str().to_owned(),
                OsString::from(request.start_point()),
            ];
            let result = run_git(&self.git, request.repository(), &arguments).await;
            match result {
                Ok(()) => Ok(Worktree::new(
                    request.destination().to_path_buf(),
                    request.branch().clone(),
                )),
                Err(error) => {
                    if tokio::fs::try_exists(request.destination())
                        .await
                        .unwrap_or(false)
                    {
                        let cleanup = vec![
                            OsString::from("worktree"),
                            OsString::from("remove"),
                            OsString::from("--force"),
                            request.destination().as_os_str().to_owned(),
                        ];
                        let _cleanup_result =
                            run_git(&self.git, request.repository(), &cleanup).await;
                    }
                    Err(error)
                }
            }
        })
    }
    fn remove<'a>(
        &'a self,
        repository: &'a Path,
        worktree: &'a Worktree,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            if !tokio::fs::try_exists(worktree.path())
                .await
                .map_err(io_error)?
            {
                return Err(worktree_git_err!(NotFound, "worktree does not exist"));
            }
            let status = run_git_output(
                &self.git,
                worktree.path(),
                &[OsString::from("status"), OsString::from("--porcelain=v1")],
            )
            .await?;
            if !status.stdout.is_empty() {
                return Err(worktree_git_err!(
                    Dirty,
                    "worktree contains uncommitted changes"
                ));
            }
            run_git(
                &self.git,
                repository,
                &[
                    OsString::from("worktree"),
                    OsString::from("remove"),
                    worktree.path().as_os_str().to_owned(),
                ],
            )
            .await
        })
    }
}

async fn run_git(
    git: &std::ffi::OsStr,
    directory: &Path,
    arguments: &[OsString],
) -> Result<(), Error> {
    let output = run_git_output(git, directory, arguments).await?;
    if output.status.success() {
        Ok(())
    } else {
        Err(worktree_git_err!(Git, "git worktree operation failed"))
    }
}

async fn run_git_output(
    git: &std::ffi::OsStr,
    directory: &Path,
    arguments: &[OsString],
) -> Result<std::process::Output, Error> {
    let mut command = Command::new(git);
    command
        .current_dir(directory)
        .args(arguments)
        .env("GIT_TERMINAL_PROMPT", "0")
        .kill_on_drop(true);
    let output = command
        .output()
        .await
        .map_err(|error| worktree_git_err!(Spawn, "failed to run git", error,))?;
    if output.stdout.len().saturating_add(output.stderr.len()) > MAX_GIT_OUTPUT {
        return Err(worktree_git_err!(Git, "git output exceeded its limit"));
    }
    Ok(output)
}

fn io_error(error: std::io::Error) -> Error {
    worktree_git_err!(Io, "worktree filesystem operation failed", error,)
}

fn _assert_send_sync<T: Send + Sync>() {}
const _: fn() = _assert_send_sync::<GitWorktreeManager>;

pub mod prelude;

pub mod re_exports;

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    use worktree::BranchName;

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!(
                "tau-worktree-test-{}-{}",
                std::process::id(),
                TEST_COUNTER.fetch_add(1, Ordering::Relaxed)
            )))
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _cleanup = std::fs::remove_dir_all(&self.0);
        }
    }

    async fn git(directory: &Path, arguments: &[&str]) {
        let status = Command::new("git")
            .current_dir(directory)
            .args(arguments)
            .env("GIT_TERMINAL_PROMPT", "0")
            .status()
            .await
            .expect("git starts");
        assert!(status.success(), "git fixture command failed");
    }

    async fn repository(fixture: &Fixture) -> PathBuf {
        let repository = fixture.0.join("repository");
        tokio::fs::create_dir_all(&repository)
            .await
            .expect("create repository");
        git(&repository, &["init", "-q"]).await;
        git(&repository, &["config", "user.name", "Tau Test"]).await;
        git(
            &repository,
            &["config", "user.email", "tau@example.invalid"],
        )
        .await;
        tokio::fs::write(repository.join("README"), b"fixture")
            .await
            .expect("write fixture");
        git(&repository, &["add", "README"]).await;
        git(&repository, &["commit", "-qm", "fixture"]).await;
        repository
    }

    #[tokio::test]
    async fn creates_and_removes_clean_worktree_non_interactively() {
        let fixture = Fixture::new();
        let repository = repository(&fixture).await;
        let destination = fixture.0.join("worktree");
        let request = WorktreeRequest::new(
            &repository,
            &destination,
            BranchName::new("tau/test-clean").expect("branch"),
            "HEAD",
        )
        .expect("request");
        let manager = GitWorktreeManager::default();
        let worktree = manager.create(request).await.expect("create worktree");
        manager
            .remove(&repository, &worktree)
            .await
            .expect("remove clean worktree");
        assert!(!destination.exists());
    }

    #[tokio::test]
    async fn preserves_dirty_worktree_and_reports_collision() {
        let fixture = Fixture::new();
        let repository = repository(&fixture).await;
        let destination = fixture.0.join("worktree");
        let request = WorktreeRequest::new(
            &repository,
            &destination,
            BranchName::new("tau/test-dirty").expect("branch"),
            "HEAD",
        )
        .expect("request");
        let manager = GitWorktreeManager::default();
        let worktree = manager.create(request).await.expect("create worktree");
        tokio::fs::write(destination.join("dirty"), b"change")
            .await
            .expect("write dirty file");
        assert_eq!(
            manager
                .remove(&repository, &worktree)
                .await
                .expect_err("dirty is preserved")
                .kind(),
            ErrorKind::Dirty
        );
        let collision = WorktreeRequest::new(
            &repository,
            &destination,
            BranchName::new("tau/test-other").expect("branch"),
            "HEAD",
        )
        .expect("request");
        assert_eq!(
            manager
                .create(collision)
                .await
                .expect_err("collision")
                .kind(),
            ErrorKind::Collision
        );
    }
}
