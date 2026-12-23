//! Shared startup and lifecycle helpers for hn-code executables.
//!
//! This crate intentionally owns only process concerns: argument-parser
//! access, diagnostics initialization, runtime creation, and finite deadline
//! calculation. Product crates retain their own configuration and error
//! categories.
#![forbid(unsafe_code)]

use std::{
    error::Error as StdError,
    future::Future,
    io,
    time::{Duration, Instant},
};

pub use background::{InviteRequest, start_background_master};
pub use data_dir::{default_master_data_dir, default_master_data_dir_from};
pub use entries::{KnownEntry, client_config_entry, master_data_entry};
pub use host::host_name;
pub use local::{
    LocalMaster, LocalMasterStatus, RunningMaster, StopOutcome, local_master_status,
    master_log_path, stop_local_master,
};
pub use panic_hook::install_panic_hook;

/// The default upper bound for one executable operation.
pub const DEFAULT_OPERATION_TIMEOUT: Duration = Duration::from_secs(30);

/// What a master says when its stored data was written by an older version; a start
/// failure whose cause contains it is [`ErrorKind::StaleData`].
pub const STALE_DATA_MESSAGE: &str = "stored data was written by an older version of hn-code";

/// Returns a deadline for `timeout` measured from now.
///
/// `None` is returned if the platform cannot represent the resulting instant.
/// Callers should treat that as a configuration error rather than falling
/// back to an unbounded operation.
pub fn deadline_after(timeout: Duration) -> Option<Instant> {
    Instant::now().checked_add(timeout)
}

/// Initializes process diagnostics without making logging a startup failure.
///
/// `HN_CODE_LOG` may contain a regular `tracing_subscriber` filter expression. If
/// it is absent, verbosity selects `info`, `debug`, or `trace`. Logs are
/// written to stderr so they never interleave with a process's own stdout
/// output (e.g. the CLI's machine-readable JSON or interactive prompts). If
/// `HN_CODE_LOG_FILE` names a path, logs are also appended there (parent
/// directories are created as needed); a file that cannot be opened is
/// reported once on stderr and otherwise ignored, since a broken log
/// destination must never stop a process from starting. A process may call
/// this once; a second call is intentionally ignored so tests and embedding
/// applications can install their own subscriber first.
pub fn init_tracing(verbosity: u8) {
    use tracing_subscriber::fmt::writer::MakeWriterExt;

    install_panic_hook();

    let default_filter = match verbosity {
        0 => "info",
        1 => "debug",
        _ => "trace",
    };
    let filter = std::env::var("HN_CODE_LOG").unwrap_or_else(|_| default_filter.to_owned());
    let env_filter = tracing_subscriber::EnvFilter::new(filter);
    let log_file =
        std::env::var_os("HN_CODE_LOG_FILE").and_then(|path| open_log_file(path.as_ref()));

    let _initialization_result = match log_file {
        Some(file) => tracing_subscriber::fmt()
            .with_env_filter(env_filter)
            .with_writer(io::stderr.and(file))
            .try_init(),
        None => tracing_subscriber::fmt()
            .with_env_filter(env_filter)
            .with_writer(io::stderr)
            .try_init(),
    };
}

fn open_log_file(path: &std::path::Path) -> Option<std::fs::File> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        eprintln!(
            "hn-code: failed to create log directory {}: {error}",
            parent.display()
        );
        return None;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| {
            eprintln!(
                "hn-code: failed to open log file {}: {error}",
                path.display()
            )
        })
        .ok()
}

/// Runs one process future on hn-code's configured multithreaded runtime.
///
/// Runtime construction is kept here so executables have one consistent
/// startup boundary. The returned I/O error only describes runtime creation;
/// the future's result is returned unchanged.
pub fn block_on<F>(future: F) -> io::Result<F::Output>
where
    F: Future,
{
    let runtime = runtime_base::tokio::runtime::Runtime::new()?;
    Ok(runtime.block_on(future))
}

/// Writes the safe top-level diagnostic for a failed process operation.
///
/// Error sources are deliberately not recursively printed here: source text
/// is an implementation diagnostic and may contain filesystem or transport
/// details unsuitable for a CLI user. Callers that need structured logging
/// should log the error before calling this helper.
pub fn report_error(error: &(dyn StdError + Send + Sync + 'static)) {
    eprintln!("hn-code: {error}");
}

error_base::define_error!(
    Error,
    ErrorKind,
    process_err {
        InvalidTimeout,
        Io,
        Startup,
        Control,
        Timeout,
        Config,
        StaleData
    }
);

mod background;
mod data_dir;
mod entries;
mod exec;
mod host;
mod local;
mod panic_hook;
mod platform;
mod prelude;
