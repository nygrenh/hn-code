//! Termination and reaping of a git child and its process group.
#![cfg_attr(
    not(unix),
    expect(unused_variables, reason = "process groups are unix-only")
)]
use crate::prelude::*;

#[cfg(unix)]
use std::{process::Stdio, time::Duration};
use tokio::process::Child;
#[cfg(unix)]
use tokio::process::Command;

/// Kills the process group and the direct child, then waits for the child.
pub(super) async fn terminate(
    child: &mut Child,
    group: Option<u32>,
    direct_exited: bool,
) -> Result<(), Error> {
    #[cfg(unix)]
    if let Some(id) = group {
        signal_group(id, "-KILL").await?;
    }
    if !direct_exited {
        child
            .start_kill()
            .map_err(|error| worktree_git_err!(Cleanup, "failed to terminate git", error))?;
        child
            .wait()
            .await
            .map_err(|error| worktree_git_err!(Cleanup, "failed to reap git", error))?;
    }
    Ok(())
}

/// Kills descendants git left behind after a normal exit.
pub(super) async fn reap_group(group: Option<u32>) -> Result<(), Error> {
    #[cfg(unix)]
    if let Some(id) = group
        && run_kill(id, "-0").await?.success()
    {
        signal_group(id, "-KILL").await?;
    }
    Ok(())
}

#[cfg(unix)]
async fn signal_group(id: u32, signal: &str) -> Result<(), Error> {
    let status = run_kill(id, signal).await?;
    // A group that is already gone needs no signal.
    if !status.success() && run_kill(id, "-0").await?.success() {
        let source = std::io::Error::other(format!("kill exited with {status}"));
        return Err(worktree_git_err!(
            Cleanup,
            "git process-group signal failed",
            source
        ));
    }
    tokio::time::sleep(Duration::from_millis(10)).await;
    Ok(())
}

#[cfg(unix)]
async fn run_kill(id: u32, signal: &str) -> Result<std::process::ExitStatus, Error> {
    let group = format!("-{id}");
    #[cfg(target_os = "linux")]
    let kill = "/bin/kill";
    #[cfg(not(target_os = "linux"))]
    let kill = "kill";
    Command::new(kill)
        .args([signal, "--", &group])
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .status()
        .await
        .map_err(|error| worktree_git_err!(Cleanup, "failed to signal git process group", error))
}
