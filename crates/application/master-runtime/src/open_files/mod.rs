//! The open-file limit check at startup (S3-3 §8.7): `RLIMIT_NOFILE` must hold
//! `max_open_sessions × nofile_per_session + nofile_reserved`, else `max_open_sessions` is
//! lowered. A no-op off unix.
use crate::prelude::*;

use observe_base::tracing::warn;

use crate::RuntimeConfig;

/// Reads the soft open-file limit; tests inject their own.
pub(crate) trait NofileLimit: Send + Sync {
    /// The soft limit; `None` when unlimited or not known on this platform.
    fn soft_limit(&self) -> Option<u64>;
}

/// The process's own `RLIMIT_NOFILE`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ProcessNofile;

impl NofileLimit for ProcessNofile {
    #[cfg(unix)]
    fn soft_limit(&self) -> Option<u64> {
        rustix::process::getrlimit(rustix::process::Resource::Nofile).current
    }

    #[cfg(not(unix))]
    fn soft_limit(&self) -> Option<u64> {
        None
    }
}

/// Lowers `max_open_sessions` to what `limit` holds, logging a warning when it does.
///
/// # Errors
///
/// `Invalid { field: "max_open_sessions" }` when the limit holds not even one session.
pub(crate) fn fit(config: RuntimeConfig, limit: &dyn NofileLimit) -> Result<RuntimeConfig, Error> {
    let Some(soft) = limit.soft_limit() else {
        return Ok(config);
    };
    let parts = config.parts();
    let wanted = parts.max_open_sessions;
    let room = soft.saturating_sub(parts.nofile_reserved) / parts.nofile_per_session;
    let fitting = usize::try_from(room).unwrap_or(usize::MAX);
    if fitting >= wanted {
        return Ok(config);
    }
    if fitting == 0 {
        return Err(master_runtime_err!(
            Invalid {
                field: "max_open_sessions"
            },
            "open-file limit leaves no room for a session"
        ));
    }
    warn!(
        nofile = soft,
        configured = wanted,
        lowered = fitting,
        "open-file limit too low; max_open_sessions lowered"
    );
    Ok(config.with_max_open_sessions(fitting))
}
