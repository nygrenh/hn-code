//! Error constructors shared across the runtime.
use crate::prelude::*;

impl Error {
    /// The state owner is gone or stopping; nothing was queued.
    pub(crate) fn shutting_down() -> Self {
        client_runtime_err!(ShuttingDown, "client runtime is shutting down")
    }

    /// A key-store or registry failure, keeping its source.
    pub(crate) fn local_store<E>(message: &'static str, source: E) -> Self
    where
        E: std::error::Error + Send + Sync + 'static,
    {
        client_runtime_err!(LocalStore, message, source)
    }

    /// A task or blocking-pool failure, keeping its source.
    pub(crate) fn runtime<E>(message: &'static str, source: E) -> Self
    where
        E: std::error::Error + Send + Sync + 'static,
    {
        client_runtime_err!(Runtime, message, source)
    }
}
