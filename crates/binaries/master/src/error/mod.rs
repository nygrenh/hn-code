//! Error reporting and translations from the composed crates.
use crate::prelude::*;

use std::process::ExitCode;

use observe_base::tracing::debug;

/// Machine-readable name of an error kind, printed after the message.
pub(crate) const fn kind_name(kind: &ErrorKind) -> &'static str {
    match kind {
        ErrorKind::Usage => "usage",
        ErrorKind::Config => "config",
        ErrorKind::DataDirLocked => "data_dir_locked",
        ErrorKind::DataDir => "data_dir",
        ErrorKind::DataDirLost => "data_dir_lost",
        ErrorKind::Store => "store",
        ErrorKind::Runtime => "runtime",
        ErrorKind::Endpoint => "endpoint",
        ErrorKind::Invite => "invite",
        ErrorKind::UnknownDevice => "unknown_device",
        ErrorKind::Timeout => "timeout",
    }
}

/// The process exit code of a failure.
pub(crate) const fn exit_code(kind: &ErrorKind) -> u8 {
    match kind {
        ErrorKind::Usage | ErrorKind::Config => 2,
        ErrorKind::DataDirLocked => 3,
        ErrorKind::DataDir | ErrorKind::Store => 4,
        ErrorKind::DataDirLost => 5,
        ErrorKind::Runtime
        | ErrorKind::Endpoint
        | ErrorKind::Invite
        | ErrorKind::UnknownDevice
        | ErrorKind::Timeout => 1,
    }
}

/// Prints the safe message and kind to stderr; sources go to the debug log only.
pub(crate) fn report(error: &Error) -> ExitCode {
    debug!(?error, "command failed");
    let kind = error.kind();
    eprintln!("hn-code-master: {} ({})", error.message(), kind_name(&kind));
    ExitCode::from(exit_code(&kind))
}

/// Like [`report`], but a lock conflict names the holder of `data_dir` and what to do.
/// `reset` words it for `--reset-db`.
pub(crate) fn report_in(error: &Error, data_dir: &std::path::Path, reset: bool) -> ExitCode {
    let kind = error.kind();
    if !matches!(kind, ErrorKind::DataDirLocked) {
        return report(error);
    }
    debug!(?error, "command failed");
    eprintln!(
        "hn-code-master: {}",
        crate::control::locked_message(data_dir, reset)
    );
    ExitCode::from(exit_code(&kind))
}

impl Error {
    /// Translates a runtime failure, keeping the lock and data-directory kinds apart.
    pub(crate) fn runtime(error: master_runtime::Error, message: &'static str) -> Self {
        match error.kind() {
            master_runtime::ErrorKind::DataDirLocked => master_err!(
                DataDirLocked,
                "another master holds the data directory",
                error
            ),
            master_runtime::ErrorKind::InsecurePermissions
            | master_runtime::ErrorKind::Invalid { field: "data_dir" } => {
                let reason = error.message().to_string();
                master_err!(DataDir, reason, error)
            }
            master_runtime::ErrorKind::Io => {
                let reason = format!("{message}: {}", root_cause(&error));
                master_err!(DataDir, reason, error)
            }
            master_runtime::ErrorKind::Timeout => master_err!(Timeout, message, error),
            _ => master_err!(Runtime, message, error),
        }
    }

    /// Translates a failure to open `master.db`: an older schema is named as such,
    /// anything else carries its own reason.
    pub(crate) fn store_open(error: catalog::Error) -> Self {
        if matches!(error.kind(), catalog::ErrorKind::SchemaMismatch) {
            return master_err!(Store, process_base::STALE_DATA_MESSAGE, error);
        }
        let reason = format!("master database not opened: {}", root_cause(&error));
        master_err!(Store, reason, error)
    }

    /// Translates an endpoint failure.
    pub(crate) fn endpoint(error: master_endpoint::Error, message: &'static str) -> Self {
        match error.kind() {
            master_endpoint::ErrorKind::Timeout => master_err!(Timeout, message, error),
            _ => master_err!(Endpoint, message, error),
        }
    }
}

/// The innermost source's text, such as the operating system's reason.
fn root_cause(error: &(dyn std::error::Error + 'static)) -> String {
    let mut cause = error;
    while let Some(next) = cause.source() {
        cause = next;
    }
    cause.to_string()
}
