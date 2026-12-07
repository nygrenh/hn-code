//! Job containment of process trees on Windows.
#![cfg(windows)]

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use hn_code_process_tree_base::{ErrorKind, Job, spawn};
use tokio::process::Command;

/// Upper bound for any single test wait.
const BOUND: Duration = Duration::from_secs(20);
/// Longer than the grandchild's delay before it writes its marker.
const MARKER_WAIT: Duration = Duration::from_secs(4);

static FIXTURES: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "hn-code-process-tree-{}-{}",
            std::process::id(),
            FIXTURES.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("fixture directory");
        Self(path)
    }

    fn marker(&self) -> PathBuf {
        self.0.join("late")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap_or_default();
    }
}

/// `cmd.exe` running `script` verbatim.
fn cmd(script: &str) -> Command {
    let mut command = Command::new("cmd.exe");
    command
        .raw_arg(format!("/D /S /C \"{script}\""))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    command
}

/// A leader that sleeps while a background grandchild writes `marker` after ~2 s.
fn tree(marker: &Path) -> Command {
    cmd(&format!(
        "start /B \"\" cmd /D /C \"ping -n 3 127.0.0.1 >nul & echo late>{}\" & ping -n 30 127.0.0.1 >nul",
        marker.display()
    ))
}

async fn wait_for_processes(job: &Job, at_least: u32) {
    tokio::time::timeout(BOUND, async {
        while job.active_processes().expect("query") < at_least {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("tree started");
}

#[tokio::test]
async fn terminate_kills_a_grandchild_and_empties_the_job() {
    let fixture = Fixture::new();
    let (mut child, job) = spawn(&mut tree(&fixture.marker())).expect("spawn");
    wait_for_processes(&job, 3).await;

    job.terminate().expect("terminate");
    tokio::time::timeout(BOUND, child.wait())
        .await
        .expect("reaped in time")
        .expect("reaped");
    tokio::time::timeout(BOUND, async {
        while job.active_processes().expect("query") > 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("job emptied");

    tokio::time::sleep(MARKER_WAIT).await;
    assert!(!fixture.marker().exists(), "grandchild outlived the job");
}

#[tokio::test]
async fn dropping_the_job_kills_the_tree() {
    let fixture = Fixture::new();
    let (mut child, job) = spawn(&mut tree(&fixture.marker())).expect("spawn");
    wait_for_processes(&job, 3).await;

    drop(job);
    tokio::time::timeout(BOUND, child.wait())
        .await
        .expect("reaped in time")
        .expect("reaped");
    tokio::time::sleep(MARKER_WAIT).await;
    assert!(!fixture.marker().exists(), "grandchild outlived the job");
}

#[tokio::test]
async fn a_natural_exit_leaves_an_empty_job() {
    let (mut child, job) = spawn(&mut cmd("exit 7")).expect("spawn");
    let status = tokio::time::timeout(BOUND, child.wait())
        .await
        .expect("exited in time")
        .expect("exited");
    assert_eq!(status.code(), Some(7));
    assert_eq!(job.active_processes().expect("query"), 0);
}

#[tokio::test]
async fn a_missing_program_is_a_spawn_error() {
    let mut command = Command::new("hn-code-process-tree-missing-program.exe");
    let error = spawn(&mut command).expect_err("missing program");
    assert_eq!(error.kind(), ErrorKind::Spawn);
}
