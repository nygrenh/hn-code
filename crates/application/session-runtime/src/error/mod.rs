//! The error vocabulary and the translations into it.
use crate::prelude::*;

use std::fmt;

/// Which actor inbox was full.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Inbox {
    /// Stop, rename and subscriptions.
    Control,
    /// Enqueue.
    Work,
}
impl fmt::Display for Inbox {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Control => "control",
            Self::Work => "work",
        })
    }
}

/// What a `NotFound` error is about.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RuntimeEntity {
    /// The session database or its identity.
    Session,
    /// A work item.
    Item,
    /// A turn.
    Turn,
    /// A blob named by a payload.
    Blob,
    /// An approval.
    Approval,
    /// A plan.
    Plan,
    /// A question which model writes a summary.
    SummaryChoice,
    /// A context root.
    ContextRoot,
}

impl Error {
    /// Translates a domain or store error, keeping its kind and source.
    pub(crate) fn session(source: session::Error, message: &'static str) -> Self {
        let kind = match source.kind() {
            session::ErrorKind::FenceLost => ErrorKind::FenceLost,
            session::ErrorKind::IdempotencyConflict => ErrorKind::IdempotencyConflict,
            kind => ErrorKind::Session { kind: kind.clone() },
        };
        error_base::translate(source, kind, message)
    }

    /// Translates a queue planning error, keeping its kind and source.
    pub(crate) fn queue(source: work_queue::Error) -> Self {
        let kind = ErrorKind::Queue {
            kind: source.kind().clone(),
        };
        error_base::translate(source, kind, "queue change rejected")
    }

    /// The store did not answer within `store_op_deadline`.
    pub(crate) fn timeout() -> Self {
        session_runtime_err!(Timeout, "session store operation timed out")
    }

    /// The actor has stopped.
    pub(crate) fn unavailable() -> Self {
        session_runtime_err!(Unavailable, "session actor is not running")
    }

    /// Whether a cancelled task owner refused to spawn a child.
    pub(crate) fn is_spawn_refused(&self) -> bool {
        std::error::Error::source(self)
            .and_then(|source| source.downcast_ref::<runtime_base::Error>())
            .is_some_and(|source| source.kind() == runtime_base::ErrorKind::ShuttingDown)
    }

    /// Returns `true` when the actor must stop: its state may be behind the store.
    pub(crate) fn is_fatal(&self) -> bool {
        matches!(
            self.kind(),
            ErrorKind::FenceLost
                | ErrorKind::Timeout
                | ErrorKind::Session {
                    kind: session::ErrorKind::Database
                        | session::ErrorKind::Busy
                        | session::ErrorKind::Corrupt { .. }
                        | session::ErrorKind::Conflict { .. }
                        | session::ErrorKind::Io
                        | session::ErrorKind::SchemaMismatch
                        | session::ErrorKind::Misconfigured
                }
        )
    }
}
