//! Local [`exec::CommandExecutor`] on Tokio child processes.
//!
//! Each command runs in its own process group. On timeout, cancellation or a spool
//! failure the group gets SIGTERM, then SIGKILL after the kill grace; the direct child
//! is always reaped and the pipes drained before a result returns. Dropping an
//! execution future sends SIGKILL to the group, and Tokio reaps the child.
//! [`ProcessSlots`] bounds concurrent processes: it is the master's `process` resource.
//!
//! Process-group supervision needs Unix. On other platforms
//! [`LocalExecutor::execute`](exec::CommandExecutor::execute) refuses every command
//! with [`exec::ErrorKind::Unsupported`] rather than run one it cannot fully stop.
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
        Unsupported,
        Spawn,
        Io,
        Cleanup,
        Internal
    }
);

mod config;
mod executor;
#[cfg(unix)]
mod group;
#[cfg(unix)]
mod pump;
#[cfg(unix)]
mod run;
mod slots;

pub mod prelude;
pub mod re_exports;

#[cfg(all(test, unix))]
mod tests;
