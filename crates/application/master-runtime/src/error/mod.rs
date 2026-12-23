//! Translations into this crate's error vocabulary.
use crate::prelude::*;

use std::{future::Future, time::Duration};

use tokio::time::timeout;

impl Error {
    /// Translates a catalog rule or store error, keeping its kind and source.
    pub(crate) fn catalog(source: catalog::Error, message: &'static str) -> Self {
        let kind = match source.kind() {
            catalog::ErrorKind::IdentityMismatch => ErrorKind::IdentityMismatch,
            catalog::ErrorKind::SessionUnavailable => ErrorKind::SessionUnavailable,
            kind => ErrorKind::Catalog { kind: kind.clone() },
        };
        error_base::translate(source, kind, message)
    }

    /// Translates a session actor error, keeping its kind and source.
    pub(crate) fn session(source: session_runtime::Error, message: &'static str) -> Self {
        let kind = match source.kind() {
            session_runtime::ErrorKind::Unavailable => ErrorKind::SessionUnavailable,
            kind => ErrorKind::Session { kind: kind.clone() },
        };
        error_base::translate(source, kind, message)
    }

    /// Translates a session store error, keeping its kind and source.
    pub(crate) fn session_store(source: session::Error, message: &'static str) -> Self {
        let kind = ErrorKind::SessionStore {
            kind: source.kind().clone(),
        };
        error_base::translate(source, kind, message)
    }

    /// Translates a key-store error, keeping its kind and source.
    pub(crate) fn key_store(source: key_store::Error, message: &'static str) -> Self {
        let kind = match source.kind() {
            key_store::ErrorKind::InsecurePermissions => ErrorKind::InsecurePermissions,
            kind => ErrorKind::KeyStore { kind: kind.clone() },
        };
        error_base::translate(source, kind, message)
    }

    /// Translates a failure of the environment store. Its text is safe and tells the user
    /// what to fix, so it is kept.
    pub(crate) fn environment(source: exec::Error) -> Self {
        let kind = match source.kind() {
            exec::ErrorKind::Environment { problem } => ErrorKind::Environment { problem },
            _ => ErrorKind::Internal,
        };
        let message = source.to_string();
        error_base::translate(source, kind, message)
    }

    /// Translates a blocking pool or task error.
    pub(crate) fn runtime(source: runtime_base::Error, message: &'static str) -> Self {
        let kind = match source.kind() {
            runtime_base::ErrorKind::Busy => ErrorKind::Busy,
            runtime_base::ErrorKind::ShuttingDown => ErrorKind::ShuttingDown,
            _ => ErrorKind::Internal,
        };
        error_base::translate(source, kind, message)
    }

    /// An I/O failure on the data directory.
    pub(crate) fn io(source: std::io::Error, message: &'static str) -> Self {
        master_runtime_err!(Io, message, source)
    }

    /// No entropy for an id, salt or code.
    pub(crate) fn entropy(source: impl Into<base::BoxError>, message: &'static str) -> Self {
        master_runtime_err!(Entropy, message, source.into())
    }

    /// A store operation did not finish within `store_op_deadline`.
    pub(crate) fn timeout() -> Self {
        master_runtime_err!(Timeout, "store operation timed out")
    }

    /// The runtime is shutting down.
    pub(crate) fn shutting_down() -> Self {
        master_runtime_err!(ShuttingDown, "master runtime is shutting down")
    }

    /// The session does not exist for clients: unknown, being created or being deleted.
    pub(crate) fn session_gone() -> Self {
        master_runtime_err!(
            Catalog {
                kind: catalog::ErrorKind::NotFound {
                    entity: catalog::CatalogEntity::Session
                }
            },
            "session does not exist"
        )
    }

    /// The session cannot be used now.
    pub(crate) fn unavailable(message: &'static str) -> Self {
        master_runtime_err!(SessionUnavailable, message)
    }

    /// Returns whether a session open failure is permanent until a reopen: the database
    /// is corrupt, has an unknown schema, or belongs to another session or master.
    pub(crate) fn is_permanent_open_failure(&self) -> bool {
        matches!(
            self.kind(),
            ErrorKind::Session {
                kind: session_runtime::ErrorKind::NotFound { .. }
                    | session_runtime::ErrorKind::Session {
                        kind: session::ErrorKind::Corrupt { .. }
                            | session::ErrorKind::SchemaMismatch
                            | session::ErrorKind::Misconfigured
                            | session::ErrorKind::NotFound { .. }
                    }
            }
        )
    }
}

/// Bounds a catalog store call by `deadline`.
pub(crate) async fn catalog_call<T>(
    deadline: Duration,
    call: impl Future<Output = Result<T, catalog::Error>>,
    message: &'static str,
) -> Result<T, Error> {
    timeout(deadline, call)
        .await
        .map_err(|_elapsed| Error::timeout())?
        .map_err(|source| Error::catalog(source, message))
}

/// Bounds a session store call by `deadline`.
pub(crate) async fn session_call<T>(
    deadline: Duration,
    call: impl Future<Output = Result<T, session::Error>>,
    message: &'static str,
) -> Result<T, Error> {
    timeout(deadline, call)
        .await
        .map_err(|_elapsed| Error::timeout())?
        .map_err(|source| Error::session_store(source, message))
}
