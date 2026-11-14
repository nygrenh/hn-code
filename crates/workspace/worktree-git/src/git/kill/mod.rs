//! Termination and reaping of a git child and its process group.
//!
//! On unix, git leads its own process group, signalled with rustix. Elsewhere
//! there is no group: only the direct child is killed and descendants survive.
#![cfg_attr(
    not(unix),
    expect(unused_variables, reason = "process groups are unix-only")
)]
use crate::prelude::*;

#[cfg(unix)]
use rustix::{
    io::Errno,
    process::{Pid, Signal, kill_process_group},
};
use tokio::process::Child;

/// Kills the process group and the direct child, then waits for the child.
pub(super) async fn terminate(
    child: &mut Child,
    group: Option<u32>,
    direct_exited: bool,
) -> Result<(), Error> {
    #[cfg(unix)]
    if let Some(id) = group {
        kill_group(id)?;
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
pub(super) fn reap_group(group: Option<u32>) -> Result<(), Error> {
    #[cfg(unix)]
    if let Some(id) = group {
        kill_group(id)?;
    }
    Ok(())
}

/// Sends SIGKILL to the group; a group that is already gone needs no signal.
#[cfg(unix)]
fn kill_group(id: u32) -> Result<(), Error> {
    let pid = i32::try_from(id)
        .ok()
        .and_then(Pid::from_raw)
        .ok_or_else(|| worktree_git_err!(Internal, "git process id is out of range"))?;
    match kill_process_group(pid, Signal::KILL) {
        Ok(()) | Err(Errno::SRCH) => Ok(()),
        Err(error) => Err(worktree_git_err!(
            Cleanup,
            "git process-group signal failed",
            std::io::Error::from(error)
        )),
    }
}
