//! Temporary repositories with cleanup guards and bounded git fixture calls.
use hn_code_worktree_git::GitWorkspace;
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::process::Command;
use worktree::{
    BranchName, Error, OperationControl, OutputSink, PrepareRequest, RepositoryPath, Revision,
    WorktreePath,
    re_exports::{BoxFuture, CancellationToken},
};

static COUNTER: AtomicU64 = AtomicU64::new(0);
const FIXTURE_GIT_DEADLINE: Duration = Duration::from_secs(20);

/// A temporary directory holding `repo/` and `sessions/s/`, removed on drop.
pub struct Fixture {
    pub base: PathBuf,
}

impl Fixture {
    pub async fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "hn-code-git-workspace-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        tokio::fs::create_dir_all(base.join("repo"))
            .await
            .expect("repo dir");
        tokio::fs::create_dir_all(base.join("sessions/s"))
            .await
            .expect("session dir");
        let base = tokio::fs::canonicalize(&base)
            .await
            .expect("canonical base");
        Self { base }
    }

    /// Creates `repo/` on `main` with one commit and returns it.
    pub async fn repository(&self) -> RepositoryPath {
        let repo = self.base.join("repo");
        git(&repo, &["init", "-q", "-b", "main"]).await;
        git(&repo, &["config", "user.name", "hn-code Test"]).await;
        git(&repo, &["config", "user.email", "hn-code@example.invalid"]).await;
        tokio::fs::write(repo.join("README"), b"fixture\n")
            .await
            .expect("readme");
        git(&repo, &["add", "README"]).await;
        git(&repo, &["commit", "-qm", "fixture"]).await;
        RepositoryPath::new(repo).expect("repository path")
    }

    pub fn worktree(&self) -> WorktreePath {
        WorktreePath::in_session_dir(&self.base.join("sessions/s")).expect("worktree path")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _cleanup = std::fs::remove_dir_all(&self.base);
    }
}

/// Runs a fixture git command that must succeed, within a deadline.
pub async fn git(directory: &Path, arguments: &[&str]) -> String {
    let output = tokio::time::timeout(
        FIXTURE_GIT_DEADLINE,
        Command::new("git")
            .current_dir(directory)
            .args(arguments)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .kill_on_drop(true)
            .output(),
    )
    .await
    .expect("fixture git within deadline")
    .expect("git starts");
    assert!(output.status.success(), "fixture git {arguments:?} failed");
    String::from_utf8(output.stdout)
        .expect("utf-8")
        .trim()
        .to_owned()
}

pub fn control() -> OperationControl {
    OperationControl::with_timeout(Duration::from_secs(20), CancellationToken::new())
        .expect("control")
}

pub fn branch() -> BranchName {
    BranchName::new("hn-code/project/session").expect("branch")
}

pub async fn head(directory: &Path) -> Revision {
    Revision::new(git(directory, &["rev-parse", "HEAD"]).await).expect("revision")
}

pub async fn prepare_request(fixture: &Fixture, repository: &RepositoryPath) -> PrepareRequest {
    PrepareRequest::new(
        repository.clone(),
        fixture.worktree(),
        branch(),
        head(repository.as_path()).await,
    )
    .expect("prepare request")
}

pub fn workspace() -> GitWorkspace {
    GitWorkspace::default()
}

/// Collects sunk diff bytes.
#[derive(Default)]
pub struct VecSink(pub Vec<u8>);

impl OutputSink for VecSink {
    fn write<'a>(&'a mut self, chunk: &'a [u8]) -> BoxFuture<'a, Result<(), Error>> {
        self.0.extend_from_slice(chunk);
        Box::pin(async { Ok(()) })
    }
}
