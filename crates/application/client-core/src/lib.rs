//! Client-side orchestration for a validated replica and sync cursor.
//!
//! The client keeps protocol DTOs at the wire boundary and stores semantic
//! [`id_base::SessionId`] and [`id_base::RequestId`] values internally. Event
//! application validates before persistence and updates in-memory state only
//! after the store accepts the event.
//!
//! ```
//! use tau_client_core::ApplyResult;
//!
//! assert_eq!(ApplyResult::Applied, ApplyResult::Applied);
//! ```
#![forbid(unsafe_code)]

use id_base::{RequestId, SessionId};
use protocol::{Command, Cursor, Frame, Message, SyncResponse, WireEvent};
use replica::{Replica, ReplicaSnapshot, ReplicaStore};
use sync::{IngestDecision, SyncState};

error_base::define_error!(
    Error,
    ErrorKind,
    client_core_err {
        Store,
        Sync,
        Replica
    }
);

/// The result of applying one remote event.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApplyResult {
    Applied,
    Duplicate,
}

/// A client-side replica and synchronization coordinator.
pub struct Client<S> {
    session_id: SessionId,
    store: S,
    replica: Replica,
    sync: SyncState,
}

impl<S: ReplicaStore> Client<S> {
    /// Loads a client from a replica store, validating any existing history.
    ///
    /// # Errors
    ///
    /// Returns a source-preserving store, sync, or replica error. No client is
    /// returned when the persisted history is invalid.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation is
    /// observed while loading the store; because this operation is read-only,
    /// no client state is committed and the store future owns its connection
    /// cleanup. The complete persisted history is validated before the client
    /// is returned, and no task is detached.
    pub async fn load(store: S, session_id: SessionId) -> Result<Self, Error> {
        let events = store.load(session_id).await.map_err(store_error)?;
        let (replica, sync) = if events.is_empty() {
            (Replica::new(session_id), SyncState::new(session_id))
        } else {
            let replica = Replica::from_events(session_id, events).map_err(replica_error)?;
            let sync = SyncState::from_history(session_id, replica.events().iter().cloned())
                .map_err(sync_error)?;
            (replica, sync)
        };
        Ok(Self {
            session_id,
            store,
            replica,
            sync,
        })
    }

    /// Creates a client with an empty in-memory replica.
    pub fn from_empty(store: S, session_id: SessionId) -> Self {
        Self {
            session_id,
            store,
            replica: Replica::new(session_id),
            sync: SyncState::new(session_id),
        }
    }

    /// Returns the session identifier.
    pub fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Returns the current replica projection.
    pub fn snapshot(&self) -> ReplicaSnapshot {
        self.replica.snapshot()
    }

    /// Returns the passive protocol cursor.
    pub fn cursor(&self) -> Cursor {
        self.sync.cursor()
    }

    /// Builds a wire resume command for a request.
    pub fn resume_frame(&self, request_id: RequestId) -> Frame {
        Frame::new(Message::Resume(self.sync.resume(request_id)))
    }

    /// Builds a wire pairing command for a request.
    pub fn pair_frame(&self, request_id: RequestId, code: impl Into<String>) -> Frame {
        Frame::new(Message::Command(Command::Pair {
            request_id: request_id.into(),
            code: code.into(),
        }))
    }

    /// Builds a wire append-message command for a request.
    pub fn append_message_command(
        &self,
        request_id: RequestId,
        content: impl Into<String>,
    ) -> Frame {
        Frame::new(Message::Command(Command::AppendMessage {
            request_id: request_id.into(),
            session_id: self.session_id.into(),
            content: content.into(),
        }))
    }

    /// Validates, persists, and projects one received wire event.
    ///
    /// # Errors
    ///
    /// Returns a sync, replica, or store error. The in-memory cursor and
    /// projection remain unchanged when validation or persistence fails.
    ///
    /// The caller owns the deadline. Validation and projection are prepared in
    /// temporary values before the store await. If cancellation happens before
    /// the store commit, the client remains unchanged; if the store commit is
    /// already in progress, disk state may be uncertain while this client's
    /// in-memory state remains unchanged. Reload before retrying rather than
    /// appending blindly. The store owns connection cleanup and this method
    /// creates no detached task.
    pub async fn apply_received_event(&mut self, event: WireEvent) -> Result<ApplyResult, Error> {
        let mut sync = self.sync.clone();
        let decision = sync.ingest(&event).map_err(sync_error)?;
        if decision == IngestDecision::Duplicate {
            return Ok(ApplyResult::Duplicate);
        }

        let log_event = replica::from_wire_event(&event).map_err(replica_error)?;
        let mut replica = self.replica.clone();
        if !replica.apply(log_event.clone()).map_err(replica_error)? {
            return Ok(ApplyResult::Duplicate);
        }
        self.store
            .append(self.session_id, vec![log_event])
            .await
            .map_err(store_error)?;
        self.sync = sync;
        self.replica = replica;
        Ok(ApplyResult::Applied)
    }

    /// Applies a validated sync response in event order.
    ///
    /// The operation has per-event prefix-commit semantics. Callers reload
    /// before retrying when cancellation or a store error leaves the outcome
    /// uncertain.
    ///
    /// # Errors
    ///
    /// Returns a sync, replica, or store error; invalid responses are rejected
    /// before persistence begins.
    ///
    /// The caller owns the deadline and cancellation policy. Response
    /// validation is all-or-nothing before the first store call, then events
    /// are applied in wire order with per-event prefix commits. Cancellation
    /// between events preserves the successfully committed prefix; cancellation
    /// during an individual store commit can make that event's durable outcome
    /// uncertain. The in-memory client reflects only completed event calls, so
    /// callers must reload before retrying after cancellation or a store error.
    /// No task is detached by this operation.
    pub async fn apply_sync(&mut self, response: SyncResponse) -> Result<usize, Error> {
        if SessionId::from(response.session_id) != self.session_id {
            return Err(client_core_err!(
                Sync,
                "sync response belongs to another session",
            ));
        }
        let mut preview = self.sync.clone();
        for event in &response.events {
            preview.ingest(event).map_err(sync_error)?;
        }
        if preview.cursor() != response.cursor {
            return Err(client_core_err!(
                Sync,
                "sync response cursor does not match its events",
            ));
        }
        let mut applied = 0;
        for event in response.events {
            if self.apply_received_event(event).await? == ApplyResult::Applied {
                applied += 1;
            }
        }
        Ok(applied)
    }
}

impl<S> std::fmt::Debug for Client<S> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Client")
            .field("session_id", &self.session_id)
            .field("replica", &self.replica)
            .field("sync", &self.sync)
            .finish_non_exhaustive()
    }
}

fn store_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    client_core_err!(Store, "client replica store failed", error,)
}

fn sync_error(error: sync::Error) -> Error {
    client_core_err!(Sync, "client sync state rejected an event", error,)
}

fn replica_error(error: replica::Error) -> Error {
    client_core_err!(Replica, "client replica rejected an event", error,)
}

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests {
    use super::*;
    use base::BoxFuture;
    use event_log::{EventLog, EventPayload};
    use std::sync::Mutex;
    use time_base::Timestamp;

    #[derive(Default)]
    struct MemoryStore(Mutex<Vec<event_log::LogEvent>>);

    impl ReplicaStore for MemoryStore {
        type Error = std::io::Error;

        fn load<'a>(
            &'a self,
            _session_id: SessionId,
        ) -> BoxFuture<'a, Result<Vec<event_log::LogEvent>, Self::Error>> {
            Box::pin(async move { Ok(self.0.lock().unwrap().clone()) })
        }

        fn append<'a>(
            &'a self,
            _session_id: SessionId,
            events: Vec<event_log::LogEvent>,
        ) -> BoxFuture<'a, Result<(), Self::Error>> {
            Box::pin(async move {
                self.0.lock().unwrap().extend(events);
                Ok(())
            })
        }
    }

    struct PendingAppendStore;

    impl ReplicaStore for PendingAppendStore {
        type Error = std::io::Error;

        fn load<'a>(
            &'a self,
            _session_id: SessionId,
        ) -> BoxFuture<'a, Result<Vec<event_log::LogEvent>, Self::Error>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn append<'a>(
            &'a self,
            _session_id: SessionId,
            _events: Vec<event_log::LogEvent>,
        ) -> BoxFuture<'a, Result<(), Self::Error>> {
            Box::pin(std::future::pending())
        }
    }

    #[runtime_base::tokio::test]
    async fn applies_event_and_issues_protocol_command() {
        let session_id = SessionId::new();
        let store = MemoryStore::default();
        let mut client = Client::from_empty(store, session_id);
        let mut log = EventLog::new(session_id);
        let event = log
            .append(
                id_base::EventId::new(),
                Timestamp::from_unix_timestamp(1).unwrap(),
                EventPayload::SessionStarted,
            )
            .unwrap();
        assert_eq!(
            client
                .apply_received_event(replica::to_wire_event(&event))
                .await
                .unwrap(),
            ApplyResult::Applied
        );
        assert_eq!(
            client
                .apply_received_event(replica::to_wire_event(&event))
                .await
                .unwrap(),
            ApplyResult::Duplicate
        );
        assert_eq!(client.snapshot().event_count(), 1);

        let frame = client.append_message_command(RequestId::new(), "hello");
        assert!(
            matches!(frame.message, Message::Command(Command::AppendMessage { content, .. }) if content == "hello")
        );
    }

    #[runtime_base::tokio::test]
    async fn rejects_a_sync_response_with_an_inconsistent_cursor_before_persisting() {
        let session_id = SessionId::new();
        let store = MemoryStore::default();
        let mut client = Client::from_empty(store, session_id);
        let mut log = EventLog::new(session_id);
        let event = log
            .append(
                id_base::EventId::new(),
                Timestamp::from_unix_timestamp(1).unwrap(),
                EventPayload::SessionStarted,
            )
            .unwrap();

        let response = SyncResponse {
            session_id: session_id.into(),
            events: vec![replica::to_wire_event(&event)],
            cursor: Cursor {
                next_sequence: 99,
                last_hash: Some(*event.hash().as_bytes()),
            },
            complete: true,
        };
        let error = client.apply_sync(response).await.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Sync);
        assert_eq!(client.snapshot().event_count(), 0);
        assert_eq!(client.cursor(), Cursor::beginning());
    }

    #[runtime_base::tokio::test]
    async fn cancelled_store_append_leaves_in_memory_state_uncommitted() {
        let session_id = SessionId::new();
        let mut client = Client::from_empty(PendingAppendStore, session_id);
        let mut log = EventLog::new(session_id);
        let event = log
            .append(
                id_base::EventId::new(),
                Timestamp::from_unix_timestamp(1).unwrap(),
                EventPayload::SessionStarted,
            )
            .unwrap();

        let result = tokio::time::timeout(
            std::time::Duration::from_millis(20),
            client.apply_received_event(replica::to_wire_event(&event)),
        )
        .await;
        assert!(
            result.is_err(),
            "pending store append must hit its deadline"
        );
        assert_eq!(client.snapshot().event_count(), 0);
        assert_eq!(client.cursor(), Cursor::beginning());
    }
}
