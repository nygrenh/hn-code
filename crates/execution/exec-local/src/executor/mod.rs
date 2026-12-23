//! The executor value and its port implementation.
use crate::prelude::*;

#[cfg(test)]
use std::collections::BTreeMap;
use std::{
    ffi::{OsStr, OsString},
    fmt,
    path::Path,
};

use base::BoxFuture;
use exec::{CommandExecutor, CommandRequest, CommandResult, ExecutionIo};
use process_tree_base::TreeReaper;

/// Tokio-backed local executor; see the crate docs for the process-tree contract.
pub struct LocalExecutor {
    config: LocalExecutorConfig,
    slots: ProcessSlots,
    reaper: Option<TreeReaper>,
    parent: ParentEnvironment,
}

/// Where allowlisted variables are read from.
enum ParentEnvironment {
    Process,
    #[cfg(test)]
    Fixed(BTreeMap<OsString, OsString>),
}

impl LocalExecutor {
    /// Creates an executor with its own [`ProcessSlots`].
    ///
    /// # Errors
    /// [`ErrorKind::InvalidConfiguration`] for a zero limit.
    ///
    /// # Panics
    /// Never.
    pub fn new(config: LocalExecutorConfig) -> Result<Self, Error> {
        config.validate()?;
        Ok(Self {
            slots: ProcessSlots::new(config.max_processes())?,
            config,
            reaper: None,
            parent: ParentEnvironment::Process,
        })
    }

    /// Returns the limits.
    pub const fn config(&self) -> &LocalExecutorConfig {
        &self.config
    }

    /// Returns the process slots every execution holds one of while it runs.
    pub const fn process_slots(&self) -> &ProcessSlots {
        &self.slots
    }

    /// Replaces the parent environment the allowlist reads from.
    /// Hands abandoned executions to `reaper`, whose worker the caller runs.
    ///
    /// Required for [`ExecutionIo::with_closed_notice`]: without a reaper a dropped
    /// execution is killed, but its notice is never given. The process slot of an
    /// abandoned execution then stays taken until its tree is gone.
    pub fn with_reaper(mut self, reaper: TreeReaper) -> Self {
        self.reaper = Some(reaper);
        self
    }

    pub(crate) fn reaper(&self) -> Option<TreeReaper> {
        self.reaper.clone()
    }

    #[cfg(test)]
    pub(crate) fn with_parent_environment(
        mut self,
        variables: impl IntoIterator<Item = (OsString, OsString)>,
    ) -> Self {
        self.parent = ParentEnvironment::Fixed(variables.into_iter().collect());
        self
    }

    pub(crate) fn parent_variable(&self, key: &OsStr) -> Option<OsString> {
        match &self.parent {
            ParentEnvironment::Process => std::env::var_os(key),
            #[cfg(test)]
            ParentEnvironment::Fixed(variables) => variables.get(key).cloned(),
        }
    }
}

impl fmt::Debug for LocalExecutor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalExecutor")
            .field("config", &self.config)
            .field("slots", &self.slots)
            .finish_non_exhaustive()
    }
}

impl CommandExecutor for LocalExecutor {
    fn execute<'a>(
        &'a self,
        root: &'a Path,
        request: CommandRequest,
        io: ExecutionIo<'a>,
    ) -> BoxFuture<'a, Result<CommandResult, exec::Error>> {
        Box::pin(crate::run::run(self, root, request, io))
    }
}

/// Maps a local error to the port error, keeping it as the source.
pub(crate) fn into_port(error: Error) -> exec::Error {
    let kind = match error.kind() {
        ErrorKind::InvalidDirectory => exec::ErrorKind::InvalidDirectory,
        ErrorKind::Spawn => exec::ErrorKind::Spawn,
        ErrorKind::EnvironmentChanged => exec::ErrorKind::EnvironmentChanged,
        ErrorKind::Io => exec::ErrorKind::Io,
        ErrorKind::Cleanup => exec::ErrorKind::Cleanup,
        ErrorKind::InvalidConfiguration | ErrorKind::Internal => exec::ErrorKind::Internal,
    };
    let message = error.message().to_owned();
    error_base::translate(error, kind, message)
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<LocalExecutor>();
    assert_send_sync::<ProcessSlots>();
    assert_send_sync::<ProcessPermit>();
};
