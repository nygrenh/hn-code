use crate::prelude::*;
use base::BoxFuture;
use event_log::{EventHash, LogEvent};

/// The largest event page that a repository may materialize for history reads.
pub const MAX_SESSION_EVENT_PAGE_EVENTS: usize = 128;

/// A bounded, ordered slice of a session event history.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionEventPage {
    events: Vec<LogEvent>,
    persisted_last_sequence: u64,
    cursor_hash: Option<EventHash>,
    has_more: bool,
}

impl SessionEventPage {
    /// Creates a page after checking its ordering and resource-bound metadata.
    ///
    /// `cursor_hash` is the hash of the event immediately before the first
    /// returned event, or `None` when the page starts at sequence one.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidLifecycle`] when the page is too large,
    /// unordered, inconsistent with its persisted end, or has a broken cursor
    /// relationship. The supplied events are not modified.
    pub fn new(
        events: Vec<LogEvent>,
        persisted_last_sequence: u64,
        cursor_hash: Option<EventHash>,
        has_more: bool,
    ) -> Result<Self, Error> {
        if events.len() > MAX_SESSION_EVENT_PAGE_EVENTS {
            return Err(session_err!(
                InvalidLifecycle,
                "session event page exceeds its configured limit",
            ));
        }
        if let Some(first) = events.first() {
            if first.previous_hash() != cursor_hash {
                return Err(session_err!(
                    InvalidLifecycle,
                    "session event page cursor does not match its first event",
                ));
            }
            for pair in events.windows(2) {
                if let (Some(previous), Some(current)) = (pair.first(), pair.get(1))
                    && current.sequence() != previous.sequence().saturating_add(1)
                {
                    return Err(session_err!(
                        InvalidLifecycle,
                        "session event page is not ordered",
                    ));
                }
            }
            let last_sequence = first
                .sequence()
                .checked_add(events.len() as u64 - 1)
                .ok_or_else(|| {
                    session_err!(InvalidLifecycle, "session event sequence overflowed")
                })?;
            if last_sequence > persisted_last_sequence
                || (has_more && last_sequence == persisted_last_sequence)
                || (!has_more && last_sequence != persisted_last_sequence)
            {
                return Err(session_err!(
                    InvalidLifecycle,
                    "session event page end is inconsistent",
                ));
            }
        } else if has_more || cursor_hash.is_none() && persisted_last_sequence != 0 {
            return Err(session_err!(
                InvalidLifecycle,
                "empty session event page metadata is inconsistent",
            ));
        }
        Ok(Self {
            events,
            persisted_last_sequence,
            cursor_hash,
            has_more,
        })
    }

    /// Borrows the events in ascending sequence order.
    pub fn events(&self) -> &[LogEvent] {
        &self.events
    }

    /// Returns the last sequence persisted when this page was read.
    pub const fn persisted_last_sequence(&self) -> u64 {
        self.persisted_last_sequence
    }

    /// Returns the hash immediately before the page, when one exists.
    pub const fn cursor_hash(&self) -> Option<EventHash> {
        self.cursor_hash
    }

    /// Reports whether another bounded page follows this one.
    pub const fn has_more(&self) -> bool {
        self.has_more
    }
}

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

    /// Loads an ordered, bounded event page beginning at `next_sequence`.
    ///
    /// `page_events` must be positive and no larger than
    /// [`MAX_SESSION_EVENT_PAGE_EVENTS`]. A cursor at the persisted end is
    /// valid and returns an empty page. Implementations must not materialize
    /// the complete event history for this operation.
    ///
    /// # Errors
    ///
    /// Returns a semantic error for an invalid page request or an ahead
    /// cursor, and the adapter's source-preserving persistence error for
    /// operational failures or invalid persisted rows.
    ///
    /// The caller owns the deadline. Cancellation may be observed at any
    /// adapter await point; because this operation is read-only, it has no
    /// partial commit and leaves the repository unchanged. A successful page
    /// is ordered by ascending event sequence and contains at most
    /// `page_events` events. Implementations must not block an async executor
    /// thread, must not detach work, and must release any transaction or
    /// guard before the returned future is dropped or completes.
    fn load_page<'a>(
        &'a self,
        session_id: SessionId,
        next_sequence: u64,
        page_events: usize,
    ) -> BoxFuture<'a, Result<Option<SessionEventPage>, Self::Error>>;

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
