//! Containment, termination and reaping of a git child and its descendants.
//!
//! On unix git leads its own process group, signalled with rustix. On Windows git
//! starts suspended inside a job object (`hn-code-process-tree-base`) that kills its
//! members when terminated or dropped.
use crate::prelude::*;

#[cfg(windows)]
use process_tree_base::Job;
#[cfg(unix)]
use rustix::{
    io::Errno,
    process::{Pid, Signal, kill_process_group},
};
use tokio::process::{Child, Command};

/// The process tree of one git child.
pub(super) struct Tree {
    #[cfg(unix)]
    group: Option<u32>,
    #[cfg(windows)]
    job: Job,
}

impl Tree {
    /// Kills every remaining member; one that is already gone needs nothing.
    fn kill(&self) -> Result<(), Error> {
        #[cfg(unix)]
        if let Some(id) = self.group {
            kill_group(id)?;
        }
        #[cfg(windows)]
        self.job
            .terminate()
            .map_err(|error| worktree_git_err!(Cleanup, "git job termination failed", error))?;
        Ok(())
    }
}

/// Spawns git as the root of a new process tree.
#[cfg(unix)]
pub(super) fn spawn(command: &mut Command) -> Result<(Child, Tree), Error> {
    let child = command
        .process_group(0)
        .spawn()
        .map_err(|error| worktree_git_err!(Spawn, "failed to start git", error))?;
    let group = child.id();
    Ok((child, Tree { group }))
}

/// Spawns git as the root of a new process tree.
#[cfg(windows)]
pub(super) fn spawn(command: &mut Command) -> Result<(Child, Tree), Error> {
    let (child, job) = process_tree_base::spawn(command)
        .map_err(|error| worktree_git_err!(Spawn, "failed to start git", error))?;
    Ok((child, Tree { job }))
}

/// Kills the tree and the direct child, then waits for the child.
pub(super) async fn terminate(
    child: &mut Child,
    tree: &Tree,
    direct_exited: bool,
) -> Result<(), Error> {
    tree.kill()?;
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
pub(super) fn reap_tree(tree: &Tree) -> Result<(), Error> {
    tree.kill()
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
