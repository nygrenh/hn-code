use crate::prelude::*;

use super::{Command, Duration, GitWorktreeManager, Path, WorktreeManager, WorktreeRequest};
use std::{
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
use worktree::{BranchName, OperationControl};

fn control() -> OperationControl {
    OperationControl::new(Duration::from_secs(2)).expect("valid control")
}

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
    let worktree = manager
        .create(request, control())
        .await
        .expect("create worktree");
    manager
        .remove(&repository, &worktree, control())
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
    let worktree = manager
        .create(request, control())
        .await
        .expect("create worktree");
    tokio::fs::write(destination.join("dirty"), b"change")
        .await
        .expect("write dirty file");
    assert_eq!(
        manager
            .remove(&repository, &worktree, control())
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
            .create(collision, control())
            .await
            .expect_err("collision")
            .kind(),
        ErrorKind::Collision
    );
}

async fn stalled_git(fixture: &Fixture) -> (PathBuf, PathBuf) {
    let path = fixture.0.join("stalled-git");
    let pid_file = fixture.0.join("descendant.pid");
    tokio::fs::create_dir_all(&fixture.0)
        .await
        .expect("fixture directory");
    let script = format!(
        "#!/bin/sh\nsleep 30 &\necho $! > '{}'\nwait\n",
        pid_file.display()
    );
    tokio::fs::write(&path, script).await.expect("fake Git");
    tokio::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
        .await
        .expect("executable fake Git");
    (path, pid_file)
}

async fn descendant_stopped(pid_file: &Path) -> bool {
    let pid = std::fs::read_to_string(pid_file)
        .expect("descendant pid")
        .trim()
        .parse::<u32>()
        .expect("pid parses");
    for _attempt in 0..50 {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(status) if status.split_whitespace().nth(2) == Some("Z") => return true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
            Ok(_) | Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
        }
    }
    false
}

#[tokio::test]
async fn stalled_git_timeout_is_terminated_and_drained() {
    let fixture = Fixture::new();
    let (git, pid_file) = stalled_git(&fixture).await;
    let manager = GitWorktreeManager::new(git, Duration::from_millis(50)).expect("manager");
    tokio::fs::create_dir_all(fixture.0.join("repository"))
        .await
        .expect("repository");
    let request = WorktreeRequest::new(
        fixture.0.join("repository"),
        fixture.0.join("worktree"),
        BranchName::new("tau/timeout").expect("branch"),
        "HEAD",
    )
    .expect("request");
    assert_eq!(
        manager
            .create(request, control())
            .await
            .expect_err("times out")
            .kind(),
        ErrorKind::Timeout
    );
    assert!(descendant_stopped(&pid_file).await);
}

#[tokio::test]
async fn stalled_git_cancellation_is_terminated_and_drained() {
    let fixture = Fixture::new();
    let (git, pid_file) = stalled_git(&fixture).await;
    let manager = GitWorktreeManager::new(git, Duration::from_secs(2)).expect("manager");
    tokio::fs::create_dir_all(fixture.0.join("repository"))
        .await
        .expect("repository");
    let request = WorktreeRequest::new(
        fixture.0.join("repository"),
        fixture.0.join("worktree"),
        BranchName::new("tau/cancel").expect("branch"),
        "HEAD",
    )
    .expect("request");
    let control = control();
    let cancel = control.clone();
    let operation = manager.create(request, control);
    let trigger = async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel.cancel();
    };
    let (result, ()) = tokio::join!(operation, trigger);
    assert_eq!(result.expect_err("cancelled").kind(), ErrorKind::Cancelled);
    assert!(descendant_stopped(&pid_file).await);
}
