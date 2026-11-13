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
    ///
    /// # Panics
    /// This operation does not panic for platform path input.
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

impl AsRef<Path> for RelativeDirectory {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl TryFrom<PathBuf> for RelativeDirectory {
    type Error = Error;

    fn try_from(path: PathBuf) -> Result<Self, Self::Error> {
        Self::new(path)
    }
}

impl TryFrom<&Path> for RelativeDirectory {
    type Error = Error;

    fn try_from(path: &Path) -> Result<Self, Self::Error> {
        Self::new(path.to_owned())
    }
}

impl From<RelativeDirectory> for PathBuf {
    fn from(directory: RelativeDirectory) -> Self {
        directory.0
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
    ///
    /// # Panics
    /// This operation does not panic for argv or resource-limit input.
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
    ///
    /// # Panics
    /// This operation does not panic for platform-string keys or values.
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
    /// The direct child exited; `code` is absent when the platform cannot report one.
    Exited { code: Option<i32> },
    /// The effective caller/configuration deadline elapsed.
    TimedOut,
    /// The caller's cooperative cancellation signal was observed.
    Cancelled,
}

/// Whether retained stream bytes represent the complete stream.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureStatus {
    /// The stream ended within its retained-byte bound.
    Complete,
    /// Additional bytes existed beyond the retained-byte bound.
    Truncated,
}

/// Retained bytes for one command output stream.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CapturedOutput {
    bytes: Vec<u8>,
    status: CaptureStatus,
}
impl CapturedOutput {
    /// Creates retained output with an explicit completeness classification.
    pub fn new(bytes: Vec<u8>, status: CaptureStatus) -> Self {
        Self { bytes, status }
    }
    /// Borrows retained bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    /// Returns the completeness classification.
    pub const fn status(&self) -> CaptureStatus {
        self.status
    }
    /// Consumes the value and returns retained bytes.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

impl AsRef<[u8]> for CapturedOutput {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
/// Bounded command output and execution timing.
pub struct CommandResult {
    status: CommandStatus,
    stdout: CapturedOutput,
    stderr: CapturedOutput,
    started_at: Timestamp,
    finished_at: Timestamp,
}

impl CommandResult {
    /// Creates a terminal result after all supervised processes and pipes are drained.
    ///
    /// # Errors
    /// Returns [`ErrorKind::InvalidRequest`] when `finished_at` precedes `started_at`. Inputs are
    /// otherwise consumed atomically; an error returns no partial result.
    ///
    /// # Panics
    /// This operation does not panic for timestamp or output values.
    pub fn new(
        status: CommandStatus,
        stdout: CapturedOutput,
        stderr: CapturedOutput,
        started_at: Timestamp,
        finished_at: Timestamp,
    ) -> Result<Self, Error> {
        if finished_at < started_at {
            return Err(exec_err!(
                InvalidRequest,
                "command result timestamps are invalid"
            ));
        }
        Ok(Self {
            status,
            stdout,
            stderr,
            started_at,
            finished_at,
        })
    }

    /// Returns the terminal classification.
    pub const fn status(&self) -> CommandStatus {
        self.status
    }
    /// Returns retained standard output.
    pub fn stdout(&self) -> &[u8] {
        self.stdout.bytes()
    }
    /// Returns retained standard error.
    pub fn stderr(&self) -> &[u8] {
        self.stderr.bytes()
    }
    /// Reports whether standard output exceeded its retained-byte limit.
    pub const fn stdout_truncated(&self) -> bool {
        matches!(self.stdout.status(), CaptureStatus::Truncated)
    }
    /// Reports whether standard error exceeded its retained-byte limit.
    pub const fn stderr_truncated(&self) -> bool {
        matches!(self.stderr.status(), CaptureStatus::Truncated)
    }
    /// Returns the process start timestamp.
    pub const fn started_at(&self) -> Timestamp {
        self.started_at
    }
    /// Returns the terminal cleanup timestamp.
    pub const fn finished_at(&self) -> Timestamp {
        self.finished_at
    }
    /// Consumes the result and returns retained standard output and error.
    pub fn into_output(self) -> (CapturedOutput, CapturedOutput) {
        (self.stdout, self.stderr)
    }
}

#[derive(Clone, Debug, Default)]
/// Cloneable cooperative cancellation signal.
pub struct Cancellation(Arc<AtomicBool>);
impl Cancellation {
    /// Creates a clear cancellation signal.
    pub fn new() -> Self {
        Self::default()
    }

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
    /// Adapter-owned semantic error type.
    type Error: std::error::Error + Send + Sync + 'static;
    /// Executes one bounded command below `root`.
    ///
    /// # Errors
    /// Spawn errors start no child. Later errors may occur after start. Before returning a result,
    /// implementations terminate or observe exit for the direct child and supervised descendants,
    /// drain retained output, and preserve operational error sources. Results are ordered after
    /// permit acquisition and process start; implementations may queue requests under bounded
    /// concurrency. Potentially blocking process work must not run on an async executor worker.
    ///
    /// # Cancellation
    /// Timeout and explicit cancellation are terminal and cover queueing, execution, descendant
    /// lifetime, and pipe drainage. Dropping the future requests termination but cannot report
    /// cleanup completion; callers that require confirmed cleanup must await a terminal result.
    /// No successful return may leave a supervised descendant running or an output pipe undrained.
    ///
    /// # Panics
    /// Implementations must not panic for malformed requests, process failures, timeout, or
    /// cancellation.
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
        let directory = RelativeDirectory::try_from(PathBuf::from("src")).expect("directory");
        assert_eq!(directory.as_ref(), Path::new("src"));
        let directory_path: PathBuf = directory.into();
        assert_eq!(directory_path, PathBuf::from("src"));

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

        let output = CapturedOutput::new(b"out".to_vec(), CaptureStatus::Truncated);
        let result = CommandResult::new(
            CommandStatus::Exited { code: Some(0) },
            output,
            CapturedOutput::new(Vec::new(), CaptureStatus::Complete),
            Timestamp::UNIX_EPOCH,
            Timestamp::from_unix_millis(1_000).expect("timestamp"),
        )
        .expect("ordered result");
        assert_eq!(result.stdout(), b"out");
        assert!(result.stdout_truncated());
        let output = CapturedOutput::new(b"out".to_vec(), CaptureStatus::Complete);
        assert_eq!(output.as_ref(), b"out");
        let (stdout, _) = result.into_output();
        assert_eq!(stdout.into_bytes(), b"out");
    }

    fn assert_send_sync<T: Send + Sync>() {}
    #[test]
    fn public_execution_values_are_send_sync() {
        assert_send_sync::<Cancellation>();
        assert_send_sync::<CommandResult>();
        assert_send_sync::<CapturedOutput>();
    }

    #[test]
    fn cancellation_new_starts_clear() {
        let cancellation = Cancellation::new();
        assert!(!cancellation.is_cancelled());
        cancellation.cancel();
        assert!(cancellation.is_cancelled());
    }
}
