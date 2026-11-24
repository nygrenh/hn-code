//! Validated command requests: command line, directory, environment, bounds.
use crate::prelude::*;

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    fmt,
    path::{Component, Path, PathBuf},
    time::Duration,
};

/// Maximum argv entries or environment entries in one request.
pub const MAX_COMMAND_ITEMS: usize = 256;
/// Maximum total bytes of argv or of a shell script.
pub const MAX_COMMAND_BYTES: usize = 128 * 1024;
/// Inline output preview size used unless a request sets another.
pub const DEFAULT_PREVIEW_BYTES: usize = 4 * 1024;
/// Largest inline output preview a request may ask for.
pub const MAX_PREVIEW_BYTES: usize = 24 * 1024;
/// Parent variables [`Environment::standard`] passes through; none carry credentials.
#[cfg(not(windows))]
pub const STANDARD_INHERITED: &[&str] = &[
    "PATH", "HOME", "USER", "LOGNAME", "LANG", "LC_ALL", "LC_CTYPE", "TZ", "TMPDIR", "TERM",
];

/// Parent variables [`Environment::standard`] passes through; none carry credentials.
///
/// Windows programs, `cmd.exe` included, need these system and profile locations to start.
#[cfg(windows)]
pub const STANDARD_INHERITED: &[&str] = &[
    "PATH",
    "PATHEXT",
    "SystemRoot",
    "SystemDrive",
    "windir",
    "ComSpec",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "USERNAME",
    "APPDATA",
    "LOCALAPPDATA",
    "ProgramData",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "CommonProgramFiles",
    "CommonProgramFiles(x86)",
    "CommonProgramW6432",
    "PROCESSOR_ARCHITECTURE",
    "NUMBER_OF_PROCESSORS",
    "OS",
];

/// What to run: an argv vector or a platform shell script.
///
/// The executor picks the shell: `/bin/sh -c` on unix, `cmd.exe /D /S /C` on Windows.
/// A script is written in that shell's syntax; argv lines need no shell.
#[derive(Clone, Eq, PartialEq)]
pub struct CommandLine(Line);

#[derive(Clone, Eq, PartialEq)]
enum Line {
    Argv {
        program: OsString,
        arguments: Vec<OsString>,
    },
    Shell(String),
}

impl CommandLine {
    /// Runs `program` with `arguments`, without a shell.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidRequest`] for an empty program, a NUL byte, more than
    /// [`MAX_COMMAND_ITEMS`] arguments or more than [`MAX_COMMAND_BYTES`] in total.
    ///
    /// # Panics
    /// Never.
    pub fn argv(program: impl Into<OsString>, arguments: Vec<OsString>) -> Result<Self, Error> {
        let program = program.into();
        let total = arguments.iter().fold(program.len(), |sum, argument| {
            sum.saturating_add(argument.len())
        });
        if program.is_empty()
            || has_nul(&program)
            || arguments.len() > MAX_COMMAND_ITEMS
            || total > MAX_COMMAND_BYTES
            || arguments.iter().any(|argument| has_nul(argument))
        {
            return Err(exec_err!(InvalidRequest, "command line is invalid"));
        }
        Ok(Self(Line::Argv { program, arguments }))
    }

    /// Runs `script` in the platform shell: `/bin/sh -c` on unix, `cmd.exe` on Windows.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidRequest`] for an empty script, a NUL byte or more than
    /// [`MAX_COMMAND_BYTES`].
    ///
    /// # Panics
    /// Never.
    pub fn shell(script: impl Into<String>) -> Result<Self, Error> {
        let script = script.into();
        if script.trim().is_empty() || script.contains('\0') || script.len() > MAX_COMMAND_BYTES {
            return Err(exec_err!(InvalidRequest, "shell script is invalid"));
        }
        Ok(Self(Line::Shell(script)))
    }

    /// Returns the program and arguments of an argv command line.
    pub fn as_argv(&self) -> Option<(&OsStr, &[OsString])> {
        match &self.0 {
            Line::Argv { program, arguments } => Some((program, arguments)),
            Line::Shell(_) => None,
        }
    }

    /// Returns the script of a shell command line.
    pub fn as_shell(&self) -> Option<&str> {
        match &self.0 {
            Line::Shell(script) => Some(script),
            Line::Argv { .. } => None,
        }
    }
}

impl fmt::Debug for CommandLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Arguments and scripts may carry secrets: only shapes are shown.
        match &self.0 {
            Line::Argv { program, arguments } => f
                .debug_struct("Argv")
                .field("program", program)
                .field("argument_count", &arguments.len())
                .finish(),
            Line::Shell(script) => f
                .debug_struct("Shell")
                .field("script_bytes", &script.len())
                .finish(),
        }
    }
}

/// Normalized working directory relative to the execution root.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RelativeDirectory(PathBuf);

impl RelativeDirectory {
    /// Validates a non-empty relative path made only of normal components.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidDirectory`] for an absolute, empty, `.` or `..` path. No I/O.
    ///
    /// # Panics
    /// Never.
    pub fn new(path: impl Into<PathBuf>) -> Result<Self, Error> {
        let path = path.into();
        if path.as_os_str().is_empty()
            || path.is_absolute()
            || path
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
        {
            return Err(exec_err!(
                InvalidDirectory,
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

/// Child environment: always cleared, then allowlisted parent names plus explicit entries.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct Environment {
    inherited: BTreeSet<OsString>,
    explicit: BTreeMap<OsString, OsString>,
}

impl Environment {
    /// Inherits nothing and sets nothing.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Inherits only [`STANDARD_INHERITED`], whose names depend on the platform.
    pub fn standard() -> Self {
        Self {
            inherited: STANDARD_INHERITED.iter().map(OsString::from).collect(),
            explicit: BTreeMap::new(),
        }
    }

    /// Passes the parent's value of `key` through when the parent has one.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidRequest`] for an empty key, `=` or NUL in it, or more than
    /// [`MAX_COMMAND_ITEMS`] entries.
    ///
    /// # Panics
    /// Never.
    pub fn inherit(mut self, key: impl Into<OsString>) -> Result<Self, Error> {
        let key = key.into();
        self.check_key(&key)?;
        self.inherited.insert(key);
        Ok(self)
    }

    /// Sets `key` to `value`; overrides an inherited value of the same name.
    ///
    /// # Errors
    /// As [`Self::inherit`], plus a NUL byte in `value`.
    ///
    /// # Panics
    /// Never.
    pub fn set(
        mut self,
        key: impl Into<OsString>,
        value: impl Into<OsString>,
    ) -> Result<Self, Error> {
        let key = key.into();
        let value = value.into();
        self.check_key(&key)?;
        if has_nul(&value) {
            return Err(exec_err!(InvalidRequest, "environment value is invalid"));
        }
        self.explicit.insert(key, value);
        Ok(self)
    }

    /// Returns the parent variable names passed through.
    pub fn inherited(&self) -> impl Iterator<Item = &OsStr> {
        self.inherited.iter().map(OsString::as_os_str)
    }

    /// Returns the explicit entries.
    pub fn explicit(&self) -> impl Iterator<Item = (&OsStr, &OsStr)> {
        self.explicit
            .iter()
            .map(|(key, value)| (key.as_os_str(), value.as_os_str()))
    }

    fn check_key(&self, key: &OsStr) -> Result<(), Error> {
        if key.is_empty()
            || has_nul(key)
            || key.as_encoded_bytes().contains(&b'=')
            || self.inherited.len().saturating_add(self.explicit.len()) >= MAX_COMMAND_ITEMS
        {
            return Err(exec_err!(InvalidRequest, "environment key is invalid"));
        }
        Ok(())
    }
}

impl fmt::Debug for Environment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Environment")
            .field("inherited", &self.inherited)
            .field("explicit_keys", &self.explicit.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// One bounded command execution request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandRequest {
    command: CommandLine,
    directory: Option<RelativeDirectory>,
    environment: Environment,
    timeout: Duration,
    preview_limit: usize,
}

impl CommandRequest {
    /// Runs `command` at the execution root with [`Environment::standard`] and the default preview.
    ///
    /// `timeout` covers waiting for a process slot, the run and termination; the executor
    /// may cap it lower.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidRequest`] for a zero timeout.
    ///
    /// # Panics
    /// Never.
    pub fn new(command: CommandLine, timeout: Duration) -> Result<Self, Error> {
        if timeout.is_zero() {
            return Err(exec_err!(
                InvalidRequest,
                "command timeout must be positive"
            ));
        }
        Ok(Self {
            command,
            directory: None,
            environment: Environment::standard(),
            timeout,
            preview_limit: DEFAULT_PREVIEW_BYTES,
        })
    }

    /// Runs in `directory` below the execution root.
    #[must_use]
    pub fn with_directory(mut self, directory: RelativeDirectory) -> Self {
        self.directory = Some(directory);
        self
    }

    /// Replaces the environment policy.
    #[must_use]
    pub fn with_environment(mut self, environment: Environment) -> Self {
        self.environment = environment;
        self
    }

    /// Sets the inline preview size.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidRequest`] for zero or more than [`MAX_PREVIEW_BYTES`].
    ///
    /// # Panics
    /// Never.
    pub fn with_preview_limit(mut self, bytes: usize) -> Result<Self, Error> {
        if bytes == 0 || bytes > MAX_PREVIEW_BYTES {
            return Err(exec_err!(InvalidRequest, "preview limit is invalid"));
        }
        self.preview_limit = bytes;
        Ok(self)
    }

    /// Returns the command line.
    pub const fn command(&self) -> &CommandLine {
        &self.command
    }

    /// Returns the working directory below the root, if any.
    pub const fn directory(&self) -> Option<&RelativeDirectory> {
        self.directory.as_ref()
    }

    /// Returns the environment policy.
    pub const fn environment(&self) -> &Environment {
        &self.environment
    }

    /// Returns the requested timeout.
    pub const fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Returns the inline preview size.
    pub const fn preview_limit(&self) -> usize {
        self.preview_limit
    }
}

fn has_nul(value: &OsStr) -> bool {
    value.as_encoded_bytes().contains(&0)
}
