//! A stalled git's job object is killed with its grandchild on Windows.
#![cfg(windows)]
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test assertions and fixtures"
)]

use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use hn_code_worktree_git::GitWorkspace;
use worktree::{
    ErrorKind, OperationControl, RepositoryPath, Workspace, re_exports::CancellationToken,
};

/// Bound on how long a killed operation may take to return.
const RETURN_BOUND: Duration = Duration::from_secs(5);
/// Longer than the grandchild's delay before it writes its marker.
const MARKER_WAIT: Duration = Duration::from_secs(4);

static FIXTURES: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    base: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "hn-code-worktree-git-{}-{}",
            std::process::id(),
            FIXTURES.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(base.join("repo")).expect("fixture directory");
        Self { base }
    }

    fn marker(&self) -> PathBuf {
        self.base.join("late")
    }

    fn repository(&self) -> RepositoryPath {
        RepositoryPath::new(self.base.join("repo")).expect("path")
    }

    /// A fake git whose grandchild writes the marker after ~2 s while git stalls.
    fn stalled_git(&self) -> GitWorkspace {
        let script = self.base.join("stalled-git.cmd");
        let body = format!(
            "@echo off\r\nstart /B \"\" cmd /D /C \"ping -n 3 127.0.0.1 >nul & echo late>\"{}\"\"\r\nping -n 30 127.0.0.1 >nul\r\n",
            self.marker().display()
        );
        std::fs::write(&script, body).expect("fake git");
        GitWorkspace::new(script).expect("workspace")
    }

    async fn assert_grandchild_killed(&self) {
        tokio::time::sleep(MARKER_WAIT).await;
        assert!(!self.marker().exists(), "grandchild outlived git");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.base).unwrap_or_default();
    }
}

#[tokio::test]
async fn deadline_expiry_kills_the_grandchild_of_git() {
    let fixture = Fixture::new();
    let workspace = fixture.stalled_git();
    let control =
        OperationControl::with_timeout(Duration::from_millis(500), CancellationToken::new())
            .expect("control");
    let started = Instant::now();
    let error = workspace
        .probe(&fixture.repository(), &control)
        .await
        .expect_err("times out");
    assert_eq!(error.kind(), ErrorKind::Timeout);
    assert!(started.elapsed() < RETURN_BOUND);
    fixture.assert_grandchild_killed().await;
}

#[tokio::test]
async fn cancellation_kills_the_grandchild_of_git() {
    let fixture = Fixture::new();
    let workspace = fixture.stalled_git();
    let token = CancellationToken::new();
    let control =
        OperationControl::with_timeout(Duration::from_secs(30), token.clone()).expect("control");
    let trigger = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        token.cancel();
    };
    let started = Instant::now();
    let repository = fixture.repository();
    let (result, ()) = tokio::join!(workspace.probe(&repository, &control), trigger);
    assert_eq!(result.expect_err("cancelled").kind(), ErrorKind::Cancelled);
    assert!(started.elapsed() < RETURN_BOUND);
    fixture.assert_grandchild_killed().await;
}

#[tokio::test]
async fn a_missing_git_is_a_spawn_failure_not_a_hang() {
    let fixture = Fixture::new();
    let workspace = GitWorkspace::new(fixture.base.join("missing-git.exe")).expect("workspace");
    let started = Instant::now();
    workspace
        .probe(
            &fixture.repository(),
            &OperationControl::with_timeout(Duration::from_secs(10), CancellationToken::new())
                .expect("control"),
        )
        .await
        .expect_err("git is missing");
    assert!(started.elapsed() < RETURN_BOUND);
}
