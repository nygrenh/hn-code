use crate::{AppendResult, EventInput, IdempotencyKey, Session, SessionId};
use base::BoxFuture;

/// An open, object-compatible persistence port for validated sessions.
///
/// Downstream crates may implement this trait. Implementations must be
/// thread-safe, preserve the session/event invariants at their boundary, and
/// keep each returned future tied to the borrow of `self`. Append operations
/// may commit a durable prefix if the adapter documents that behavior; callers
/// should reload after an uncertain cancellation or operational error.
pub trait SessionRepository: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Persists a newly-created session.
    ///
    /// # Errors
    ///
    /// Returns the adapter's semantic persistence error without hiding its
    /// source chain.
    fn create<'a>(&'a self, session: Session) -> BoxFuture<'a, Result<(), Self::Error>>;

    /// Loads a session, returning `None` when it does not exist.
    ///
    /// # Errors
    ///
    /// Returns the adapter's load error. A failed load does not imply that a
    /// session is absent.
    fn load<'a>(
        &'a self,
        session_id: SessionId,
    ) -> BoxFuture<'a, Result<Option<Session>, Self::Error>>;

    /// Appends one event input and returns the resulting session.
    ///
    /// # Errors
    ///
    /// Implementations must describe partial-commit behavior for cancellation
    /// or operational failure; callers should reload before retrying an
    /// uncertain operation.
    fn append<'a>(
        &'a self,
        session_id: SessionId,
        input: EventInput,
    ) -> BoxFuture<'a, Result<Session, Self::Error>>;

    /// Appends an idempotent command and returns its event and replay status.
    ///
    /// # Errors
    ///
    /// Returns a conflict when a request identifier is reused for a different
    /// command, or the adapter's source-preserving persistence error.
    fn append_idempotent<'a>(
        &'a self,
        session_id: SessionId,
        key: IdempotencyKey,
        input: EventInput,
    ) -> BoxFuture<'a, Result<AppendResult, Self::Error>>;
}
