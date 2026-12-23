//! Local [`exec::CommandExecutor`] on Tokio child processes.
//!
//! Each command runs in its own process tree. On timeout, cancellation or a spool
//! failure the tree is stopped; the direct child is always reaped and the pipes
//! drained before a result returns, and no descendant outlives the call. Dropping an
//! execution future kills the tree; with [`LocalExecutor::with_reaper`] its end is also
//! confirmed through [`exec::ExecutionIo::with_closed_notice`].
//! [`ProcessSlots`] bounds concurrent processes: it is the master's `process` resource.
//!
//! On Unix the tree is a process group: it gets SIGTERM, then SIGKILL after the kill
//! grace. Shell scripts are POSIX `sh` syntax and run under `/bin/sh -c`.
//!
//! On Windows the tree is a job object (`hn-code-process-tree-base`): the child starts
//! suspended and joins the job before it runs, and the job kills every member when
//! closed. Windows has no SIGTERM, so a stop terminates the job at once, reports
//! [`exec::Termination::Killed`] and ignores the kill grace. Shell scripts are `cmd.exe`
//! syntax and run verbatim under `cmd.exe /D /S /C`.
//!
//! The child environment is cleared, then gets the request's allowlisted parent
//! variables ([`exec::STANDARD_INHERITED`] is per platform) and explicit entries.
#![forbid(unsafe_code)]

pub use config::LocalExecutorConfig;
pub use executor::LocalExecutor;
pub use slots::{ProcessPermit, ProcessSlots};

error_base::define_error!(
    Error,
    ErrorKind,
    exec_local_err {
        InvalidConfiguration,
        InvalidDirectory,
        Spawn,
        EnvironmentChanged,
        Io,
        Cleanup,
        Internal
    }
);

mod config;
mod executor;
mod pump;
mod run;
mod slots;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
