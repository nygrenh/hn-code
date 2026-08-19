//! Platform-neutral command execution values and open port.
#![forbid(unsafe_code)]

use std::{
    collections::BTreeMap,
    ffi::OsString,
    fmt,
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use base::BoxFuture;
use time_base::Timestamp;

error_base::define_error!(
    Error,
    ErrorKind,
    exec_err {
        InvalidRequest,
        ResourceLimit,
        Spawn,
        Io,
        Internal
    }
);

/// Maximum number of argv or environment entries in one request.
pub const MAX_COMMAND_ITEMS: usize = 256;

#[derive(Clone, Debug, Eq, PartialEq)]
/// Normalized relative working directory.
pub struct RelativeDirectory(PathBuf);

impl RelativeDirectory {
    /// Validates a non-empty relative directory with only normal path components.
    ///
    /// # Errors
    /// Returns [`ErrorKind::InvalidRequest`] for absolute, empty, current-directory, or traversal
    /// paths. Validation performs no filesystem I/O.
    pub fn new(path: impl Into<PathBuf>) -> Result<Self, Error> {
        let path = path.into();
        if path.as_os_str().is_empty()
            || path.is_absolute()
            || path
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
        {
            return Err(exec_err!(
                InvalidRequest,
                "working directory must be a normalized relative path"
            ));
        }
        Ok(Self(path))
    }
    /// Returns the validated relative path.
    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

#[derive(Clone, Eq, PartialEq)]
/// Bounded argv-based command request.
pub struct CommandRequest {
    program: OsString,
    arguments: Vec<OsString>,
    directory: Option<RelativeDirectory>,
    environment: BTreeMap<OsString, OsString>,
    clear_environment: bool,
    timeout: Duration,
    output_limit: usize,
}

impl fmt::Debug for CommandRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandRequest")
            .field("program", &self.program)
            .field("argument_count", &self.arguments.len())
            .field("directory", &self.directory)
            .field("environment_count", &self.environment.len())
            .field("clear_environment", &self.clear_environment)
            .field("timeout", &self.timeout)
            .field("output_limit", &self.output_limit)
            .finish_non_exhaustive()
    }
}

impl CommandRequest {
    /// Creates a command request with a caller deadline and per-stream output bound.
    ///
    /// # Errors
    /// Returns [`ErrorKind::InvalidRequest`] for an empty or NUL-bearing program/argument, zero
    /// timeout or output bound, or excessive argv count.
    pub fn new(
        program: impl Into<OsString>,
        arguments: Vec<OsString>,
        timeout: Duration,
        output_limit: usize,
    ) -> Result<Self, Error> {
        let program = program.into();
        if program.is_empty()
            || contains_nul(&program)
            || timeout.is_zero()
            || output_limit == 0
            || arguments.len() > MAX_COMMAND_ITEMS
            || arguments.iter().any(|argument| contains_nul(argument))
        {
            return Err(exec_err!(InvalidRequest, "command request is invalid"));
        }
        Ok(Self {
            program,
            arguments,
            directory: None,
            environment: BTreeMap::new(),
            clear_environment: true,
            timeout,
            output_limit,
        })
    }
    /// Sets a validated working directory relative to the execution root.
    pub fn with_directory(mut self, directory: RelativeDirectory) -> Self {
        self.directory = Some(directory);
        self
    }
    /// Adds an explicit environment entry while keeping values private in Debug output.
    ///
    /// # Errors
    /// Returns [`ErrorKind::InvalidRequest`] for malformed or excessive entries.
    pub fn with_environment(
        mut self,
        key: impl Into<OsString>,
        value: impl Into<OsString>,
    ) -> Result<Self, Error> {
        let key = key.into();
        let value = value.into();
        if key.is_empty()
            || contains_nul(&key)
            || contains_nul(&value)
            || key.to_string_lossy().contains('=')
            || self.environment.len() >= MAX_COMMAND_ITEMS
        {
            return Err(exec_err!(InvalidRequest, "environment entry is invalid"));
        }
        self.environment.insert(key, value);
        Ok(self)
    }
    /// Enables or disables parent environment inheritance. Inheritance defaults off.
    pub const fn inherit_environment(mut self, inherit: bool) -> Self {
        self.clear_environment = !inherit;
        self
    }
    /// Returns the program path or name.
    pub fn program(&self) -> &std::ffi::OsStr {
        &self.program
    }
    /// Returns argv entries without the program.
    pub fn arguments(&self) -> &[OsString] {
        &self.arguments
    }
    /// Returns the optional working directory.
    pub fn directory(&self) -> Option<&RelativeDirectory> {
        self.directory.as_ref()
    }
    /// Returns explicit environment entries.
    pub fn environment(&self) -> &BTreeMap<OsString, OsString> {
        &self.environment
    }
    /// Reports whether the inherited environment is cleared.
    pub const fn clears_environment(&self) -> bool {
        self.clear_environment
    }
    /// Returns the caller deadline duration.
    pub const fn timeout(&self) -> Duration {
        self.timeout
    }
    /// Returns the per-stream retained-byte limit.
    pub const fn output_limit(&self) -> usize {
        self.output_limit
    }
}

fn contains_nul(value: &std::ffi::OsStr) -> bool {
    value.to_string_lossy().contains('\0')
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
/// Terminal command classification.
pub enum CommandStatus {
    Exited { code: Option<i32> },
    TimedOut,
    Cancelled,
}

#[derive(Clone, Debug, Eq, PartialEq)]
/// Bounded command output and execution timing.
pub struct CommandResult {
    pub status: CommandStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub started_at: Timestamp,
    pub finished_at: Timestamp,
}

#[derive(Clone, Debug, Default)]
/// Cloneable cooperative cancellation signal.
pub struct Cancellation(Arc<AtomicBool>);
impl Cancellation {
    /// Requests cancellation. This operation is idempotent.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    /// Reports whether cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// Open, object-safe command executor boundary.
pub trait CommandExecutor: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;
    /// Executes one bounded command below `root`.
    ///
    /// # Errors
    /// Spawn errors start no child. Later errors may occur after start; implementations terminate
    /// and drain the child before returning.
    ///
    /// # Cancellation
    /// Timeout and explicit cancellation are terminal. Dropping the future requests termination;
    /// callers that require confirmed cleanup must await a terminal result.
    fn execute<'a>(
        &'a self,
        root: &'a Path,
        request: CommandRequest,
        cancellation: Cancellation,
    ) -> BoxFuture<'a, Result<CommandResult, Self::Error>>;
}

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_paths_and_redacts_arguments_and_environment() {
        RelativeDirectory::new("../escape").expect_err("traversal is invalid");
        let request = CommandRequest::new(
            "tool",
            vec![OsString::from("secret-argument")],
            Duration::from_secs(1),
            16,
        )
        .expect("request")
        .with_environment("TOKEN", "secret-value")
        .expect("environment");
        let debug = format!("{request:?}");
        assert!(!debug.contains("secret-argument"));
        assert!(!debug.contains("secret-value"));
    }
}
