//! Deadline expiry and cancellation kill and reap a stalled git process group.
use crate::support::Fixture;
use hn_code_worktree_git::GitWorkspace;
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use worktree::{
    ErrorKind, OperationControl, RepositoryPath, Workspace, re_exports::CancellationToken,
};

/// Bound on how long a killed operation may take to return.
const RETURN_BOUND: Duration = Duration::from_secs(5);

/// A fake git that starts a background descendant and waits on it.
async fn stalled_git(fixture: &Fixture) -> (GitWorkspace, PathBuf) {
    let script = fixture.base.join("stalled-git");
    let pid_file = fixture.base.join("descendant.pid");
    let body = format!(
        "#!/bin/sh\nsleep 30 &\necho $! > '{}'\nwait\n",
        pid_file.display()
    );
    tokio::fs::write(&script, body).await.expect("fake git");
    tokio::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700))
        .await
        .expect("executable");
    (GitWorkspace::new(script).expect("workspace"), pid_file)
}

/// Waits (bounded) until the recorded descendant is gone or a zombie.
async fn descendant_stopped(pid_file: &Path) -> bool {
    let Ok(text) = tokio::fs::read_to_string(pid_file).await else {
        return true;
    };
    let pid: u32 = text.trim().parse().expect("pid");
    for _attempt in 0..100 {
        match tokio::fs::read_to_string(format!("/proc/{pid}/stat")).await {
            Ok(stat) if stat.split_whitespace().nth(2) == Some("Z") => return true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
            Ok(_) | Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    }
    false
}

fn repository(fixture: &Fixture) -> RepositoryPath {
    RepositoryPath::new(fixture.base.join("repo")).expect("path")
}

#[tokio::test]
async fn deadline_expiry_kills_and_reaps_stalled_git() {
    let fixture = Fixture::new().await;
    let (workspace, pid_file) = stalled_git(&fixture).await;
    let control =
        OperationControl::with_timeout(Duration::from_millis(200), CancellationToken::new())
            .expect("control");
    let started = Instant::now();
    let error = workspace
        .probe(&repository(&fixture), &control)
        .await
        .expect_err("times out");
    assert_eq!(error.kind(), ErrorKind::Timeout);
    assert!(started.elapsed() < RETURN_BOUND);
    assert!(
        descendant_stopped(&pid_file).await,
        "process group is killed"
    );
}

#[tokio::test]
async fn cancellation_kills_and_reaps_stalled_git() {
    let fixture = Fixture::new().await;
    let (workspace, pid_file) = stalled_git(&fixture).await;
    let token = CancellationToken::new();
    let control =
        OperationControl::with_timeout(Duration::from_secs(30), token.clone()).expect("control");
    let trigger = async {
        while !tokio::fs::try_exists(&pid_file).await.unwrap_or(false) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        token.cancel();
    };
    let started = Instant::now();
    let repository = repository(&fixture);
    let (result, ()) = tokio::join!(workspace.probe(&repository, &control), trigger);
    assert_eq!(result.expect_err("cancelled").kind(), ErrorKind::Cancelled);
    assert!(started.elapsed() < RETURN_BOUND);
    assert!(
        descendant_stopped(&pid_file).await,
        "process group is killed"
    );
}

#[tokio::test]
async fn cancelled_or_expired_control_fails_before_starting_git() {
    let fixture = Fixture::new().await;
    let (workspace, pid_file) = stalled_git(&fixture).await;
    let token = CancellationToken::new();
    token.cancel();
    let cancelled =
        OperationControl::with_timeout(Duration::from_secs(30), token).expect("control");
    let error = workspace
        .probe(&repository(&fixture), &cancelled)
        .await
        .expect_err("cancelled");
    assert_eq!(error.kind(), ErrorKind::Cancelled);
    let expired = OperationControl::new(Instant::now(), CancellationToken::new());
    let error = workspace
        .probe(&repository(&fixture), &expired)
        .await
        .expect_err("expired");
    assert_eq!(error.kind(), ErrorKind::Timeout);
    assert!(!pid_file.exists(), "git never started");
}

/// A fake git whose grandchild sleeps; `stall` keeps git waiting on it.
async fn git_with_grandchild(fixture: &Fixture, stall: bool) -> (GitWorkspace, PathBuf) {
    let script = fixture.base.join("grandchild-git");
    let pid_file = fixture.base.join("grandchild.pid");
    // Written then renamed, so a visible pid file is complete.
    let inner = format!(
        "sleep 30 >/dev/null 2>&1 & echo \\$! > '{0}.tmp' && mv '{0}.tmp' '{0}'",
        pid_file.display()
    );
    let body = if stall {
        format!("#!/bin/sh\nsh -c \"{inner}; wait\" &\nwait\n")
    } else {
        format!("#!/bin/sh\nsh -c \"{inner}\"\nexit 0\n")
    };
    tokio::fs::write(&script, body).await.expect("fake git");
    tokio::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700))
        .await
        .expect("executable");
    (GitWorkspace::new(script).expect("workspace"), pid_file)
}

#[tokio::test]
async fn cancellation_kills_sleeping_grandchild_of_git() {
    let fixture = Fixture::new().await;
    let (workspace, pid_file) = git_with_grandchild(&fixture, true).await;
    let token = CancellationToken::new();
    let control =
        OperationControl::with_timeout(Duration::from_secs(30), token.clone()).expect("control");
    let trigger = async {
        while !tokio::fs::try_exists(&pid_file).await.unwrap_or(false) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        token.cancel();
    };
    let started = Instant::now();
    let repository = repository(&fixture);
    let (result, ()) = tokio::join!(workspace.probe(&repository, &control), trigger);
    assert_eq!(result.expect_err("cancelled").kind(), ErrorKind::Cancelled);
    assert!(started.elapsed() < RETURN_BOUND);
    assert!(pid_file.exists(), "grandchild started");
    assert!(descendant_stopped(&pid_file).await, "grandchild is killed");
}

#[tokio::test]
async fn normal_exit_kills_grandchild_left_behind_by_git() {
    let fixture = Fixture::new().await;
    let (workspace, pid_file) = git_with_grandchild(&fixture, false).await;
    let started = Instant::now();
    // The probe's verdict on empty output is irrelevant; only cleanup is checked.
    let _outcome = workspace
        .probe(&repository(&fixture), &crate::support::control())
        .await;
    assert!(started.elapsed() < RETURN_BOUND);
    assert!(pid_file.exists(), "grandchild started");
    assert!(descendant_stopped(&pid_file).await, "grandchild is killed");
}
