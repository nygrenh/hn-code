//! Shared startup and lifecycle helpers for Tau executables.
//!
//! This crate intentionally owns only process concerns: argument-parser
//! access, diagnostics initialization, runtime creation, and finite deadline
//! calculation. Product crates retain their own configuration and error
//! categories.
#![forbid(unsafe_code)]

use std::{
    error::Error,
    future::Future,
    io,
    time::{Duration, Instant},
};

/// The default upper bound for one executable operation.
pub const DEFAULT_OPERATION_TIMEOUT: Duration = Duration::from_secs(30);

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
/// `TAU_LOG` may contain a regular `tracing_subscriber` filter expression. If
/// it is absent, verbosity selects `info`, `debug`, or `trace`. Logs are
/// written to stderr so they never interleave with a process's own stdout
/// output (e.g. the CLI's machine-readable JSON or interactive prompts). A
/// process may call this once; a second call is intentionally ignored so
/// tests and embedding applications can install their own subscriber first.
pub fn init_tracing(verbosity: u8) {
    let default_filter = match verbosity {
        0 => "info",
        1 => "debug",
        _ => "trace",
    };
    let filter = std::env::var("TAU_LOG").unwrap_or_else(|_| default_filter.to_owned());
    let _initialization_result = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
        .with_writer(io::stderr)
        .try_init();
}

/// Runs one process future on Tau's configured multithreaded runtime.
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
pub fn report_error(error: &(dyn Error + Send + Sync + 'static)) {
    eprintln!("tau: {error}");
}
