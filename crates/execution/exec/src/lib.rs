//! Platform-neutral command execution port.
//!
//! [`CommandExecutor`] runs one [`CommandRequest`] in a directory confined to
//! a caller-given root, with a cleared environment plus an allowlist, a
//! per-call timeout and cancellation. Output streams live to an
//! [`OutputProgress`] and in full to an [`OutputSpool`]; the
//! [`CommandResult`] carries a bounded tail preview and, when the output did
//! not fit it, the published spool blob.
#![forbid(unsafe_code)]

pub use environment::{
    CommandEnvironment, EnvironmentControl, EnvironmentFreshness, EnvironmentProblem,
    EnvironmentSpec, EnvironmentStore, KeptEnvironment, LaunchCheck, NoEnvironments, SourceReport,
};
pub use integrity_base::{BlobDigest, EnvironmentIdentity, SourceIdentity};
pub use outcome::{CommandOutput, CommandResult, CommandStatus, SpooledOutput, Termination};
pub use port::{
    ClosedNotice, CommandExecutor, ExecutionIo, NoProgress, OutputProgress, OutputSpool,
    OutputStream,
};
pub use request::{
    CommandLine, CommandRequest, DEFAULT_PREVIEW_BYTES, Environment, MAX_COMMAND_BYTES,
    MAX_COMMAND_ITEMS, MAX_PREVIEW_BYTES, RelativeDirectory, STANDARD_INHERITED,
};
pub use runtime_base::CancellationToken;

error_base::define_error!(
    Error,
    ErrorKind,
    exec_err {
        InvalidRequest,
        InvalidDirectory,
        Unsupported,
        // The project's environment changed while the command waited; nothing started.
        EnvironmentChanged,
        Environment { problem: EnvironmentProblem },
        Spawn,
        Spool,
        Io,
        Cleanup,
        Internal
    }
);

mod environment;
mod outcome;
mod port;
mod request;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
