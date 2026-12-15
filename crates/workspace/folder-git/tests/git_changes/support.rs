//! Temporary repositories with cleanup guards and bounded git fixture calls.
use folder::{OperationControl, RepositoryPath, TrackRequest, re_exports::CancellationToken};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::process::Command;

static COUNTER: AtomicU64 = AtomicU64::new(0);
const FIXTURE_GIT_DEADLINE: Duration = Duration::from_secs(20);

/// A temporary directory holding `repo/` and `scratch/`, removed on drop.
pub struct Fixture {
    pub base: PathBuf,
}

impl Fixture {
    pub async fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "hn-code-folder-git-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        tokio::fs::create_dir_all(base.join("repo"))
            .await
            .expect("repo dir");
        let base = tokio::fs::canonicalize(&base)
            .await
            .expect("canonical base");
        Self { base }
    }

    pub fn repo(&self) -> PathBuf {
        self.base.join("repo")
    }

    pub fn request(&self) -> TrackRequest {
        let folder = RepositoryPath::new(self.repo()).expect("repository path");
        TrackRequest::new(folder, self.base.join("scratch"))
    }

    /// Creates `repo/` on `main` with one commit.
    pub async fn repository(&self) {
        let repo = self.repo();
        git(&repo, &["init", "-q", "-b", "main"]).await;
        git(&repo, &["config", "user.name", "hn-code Test"]).await;
        git(&repo, &["config", "user.email", "hn-code@example.invalid"]).await;
        self.write("tracked.txt", "one\ntwo\n").await;
        self.write("gone.txt", "bye\n").await;
        self.write(".gitignore", "ignored/\n").await;
        git(&repo, &["add", "-A"]).await;
        git(&repo, &["commit", "-qm", "fixture"]).await;
    }

    pub async fn write(&self, path: &str, contents: &str) {
        let path = self.repo().join(path);
        tokio::fs::create_dir_all(path.parent().expect("parent"))
            .await
            .expect("dirs");
        tokio::fs::write(path, contents).await.expect("write");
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
