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
use protocol::{Command, CommandEventResponse, Cursor, Frame, Message, SyncResponse, WireEvent};
use replica::{Replica, ReplicaSnapshot, ReplicaStore};
use sync::{IngestDecision, SyncState};

pub use queue::QueueCache;
mod queue;
mod workflow;

error_base::define_error!(
    Error,
    ErrorKind,
    client_core_err {
        Store,
        Sync,
        Replica,
        Protocol
    }
);

/// The result of applying one remote event.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApplyResult {
    Applied,
    Duplicate,
    /// The queue feed skipped a retained change; callers must issue
    /// [`Client::resume_queue_frame`] and reconcile from a snapshot.
    ResyncRequired,
}

/// Builds a wire pairing command without requiring an initialized session.
pub fn pair_frame(request_id: RequestId, code: impl Into<String>) -> Frame {
    Frame::new(Message::Command(Command::Pair {
        request_id: request_id.into(),
        code: code.into(),
    }))
}

/// Builds the authenticated command that creates the singleton session.
pub fn create_session_frame(request_id: RequestId) -> Frame {
    Frame::new(Message::Command(Command::CreateSession {
        request_id: request_id.into(),
    }))
}

/// A client-side replica and synchronization coordinator.
pub struct Client<S> {
    session_id: SessionId,
    store: S,
    replica: Replica,
    sync: SyncState,
    queue: QueueCache,
}

impl<S: ReplicaStore> Client<S> {
    /// Initializes a client from a correlated, durably created first event.
    ///
    /// # Errors
    ///
    /// Returns a protocol error for mismatched correlation, a non-start event,
    /// or malformed response; a replica error for invalid event semantics; or
    /// a source-preserving store error. No client is returned on error.
    ///
    /// The caller owns the deadline and cancellation policy. The complete
    /// response is validated before the first store await. Cancellation before
    /// commit leaves the store unchanged; cancellation during commit makes the
    /// durable outcome uncertain and callers must reload before retrying. The
    /// initialized in-memory state is exposed only after persistence succeeds,
    /// and this method detaches no task.
    ///
    /// # Panics
    ///
    /// This method does not panic for malformed responses, store failures,
    /// deadline expiry, or cancellation.
    pub async fn from_created_response(
        store: S,
        request_id: RequestId,
        response: CommandEventResponse,
    ) -> Result<Self, Error> {
        validate_command_event_response(request_id, &response)?;
        if response.event.sequence != 1
            || !matches!(
                response.event.payload,
                protocol::WireEventPayload::SessionStarted
            )
        {
            return Err(client_core_err!(
                Protocol,
                "create-session response does not contain the initial event",
            ));
        }
        let session_id = SessionId::from(response.session_id);
        let mut client = Self::from_empty(store, session_id);
        if client.apply_received_event(response.event).await? != ApplyResult::Applied {
            return Err(client_core_err!(
                Protocol,
                "create-session response did not initialize the replica",
            ));
        }
        Ok(client)
    }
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
            queue: QueueCache::default(),
        })
    }

    /// Creates a client with an empty in-memory replica.
    pub fn from_empty(store: S, session_id: SessionId) -> Self {
        Self {
            session_id,
            store,
            replica: Replica::new(session_id),
            sync: SyncState::new(session_id),
            queue: QueueCache::default(),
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

    /// Returns the separately maintained operational queue cache.
    pub const fn queue(&self) -> &QueueCache {
        &self.queue
    }

    /// Builds an idempotent message-enqueue command.
    pub fn enqueue_message_command(
        &self,
        request_id: RequestId,
        content: impl Into<String>,
    ) -> Frame {
        Frame::new(Message::Command(Command::EnqueueMessage {
            request_id: request_id.into(),
            session_id: self.session_id.into(),
            content: content.into(),
        }))
    }

    /// Builds an idempotent execute-enqueue command for this session.
    #[expect(clippy::too_many_arguments, reason = "mirrors the wire command")]
    pub fn enqueue_execute_command(
        &self,
        request_id: RequestId,
        workspace: impl Into<String>,
        revision: impl Into<String>,
        program: impl Into<String>,
        arguments: Vec<String>,
        directory: Option<String>,
        environment: std::collections::BTreeMap<String, String>,
        timeout_ms: u64,
        output_limit: usize,
    ) -> Frame {
        Frame::new(Message::Command(Command::EnqueueExecute {
            request_id: request_id.into(),
            session_id: self.session_id.into(),
            workspace: workspace.into(),
            revision: revision.into(),
            program: program.into(),
            arguments,
            directory,
            environment,
            timeout_ms,
            output_limit,
        }))
    }

    /// Builds a bounded queue listing request from the queue head.
    pub fn list_queue_command(&self, request_id: RequestId, page_items: u32) -> Frame {
        self.list_queue_page_command(request_id, None, page_items)
    }

    /// Builds a bounded queue listing request after an item cursor.
    pub fn list_queue_page_command(
        &self,
        request_id: RequestId,
        after: Option<id_base::Id>,
        page_items: u32,
    ) -> Frame {
        Frame::new(Message::Command(Command::ListQueue {
            request_id: request_id.into(),
            after,
            page_items,
        }))
    }

    /// Builds a request for one payload-bearing queue item detail.
    pub fn get_queue_item_command(&self, request_id: RequestId, item_id: id_base::Id) -> Frame {
        Frame::new(Message::Command(Command::GetQueueItem {
            request_id: request_id.into(),
            item_id,
        }))
    }

    /// Builds a queue-item move request using the item's current revisions.
    pub fn move_queue_item_command(
        &self,
        request_id: RequestId,
        item_id: id_base::Id,
        expected_queue_revision: u64,
        expected_item_revision: u64,
        position: u64,
    ) -> Frame {
        Frame::new(Message::Command(Command::MoveQueueItem {
            request_id: request_id.into(),
            item_id,
            expected_queue_revision,
            expected_item_revision,
            position,
        }))
    }

    /// Builds a relative queue-item move request.
    pub fn move_queue_item_relative_command(
        &self,
        request_id: RequestId,
        item_id: id_base::Id,
        expected_queue_revision: u64,
        expected_item_revision: u64,
        anchor: protocol::WireQueueMoveAnchor,
    ) -> Frame {
        Frame::new(Message::Command(Command::MoveQueueItemRelative {
            request_id: request_id.into(),
            item_id,
            expected_queue_revision,
            expected_item_revision,
            anchor,
        }))
    }

    /// Builds a queue-item replacement request.
    pub fn replace_queue_item_command(
        &self,
        request_id: RequestId,
        item_id: id_base::Id,
        expected_queue_revision: u64,
        expected_item_revision: u64,
        payload: protocol::WireQueueItemPayload,
    ) -> Frame {
        Frame::new(Message::Command(Command::ReplaceQueueItem {
            request_id: request_id.into(),
            item_id,
            expected_queue_revision,
            expected_item_revision,
            payload,
        }))
    }

    /// Builds a queue-item cancellation request.
    pub fn cancel_queue_item_command(
        &self,
        request_id: RequestId,
        item_id: id_base::Id,
        expected_queue_revision: u64,
        expected_item_revision: u64,
    ) -> Frame {
        Frame::new(Message::Command(Command::CancelQueueItem {
            request_id: request_id.into(),
            item_id,
            expected_queue_revision,
            expected_item_revision,
        }))
    }

    /// Builds a queue-change-feed resume request from the local cursor.
    pub fn resume_queue_frame(&self, request_id: RequestId, page_items: u32) -> Frame {
        Frame::new(Message::ResumeQueue(protocol::ResumeQueueRequest {
            request_id: request_id.into(),
            after: self.queue.cursor(),
            page_items,
        }))
    }

    /// Validates and atomically replaces the local queue snapshot.
    pub fn apply_queue_snapshot(
        &mut self,
        response: protocol::QueueSnapshotResponse,
    ) -> Result<(), Error> {
        self.queue.replace_snapshot(&response)
    }

    /// Validates and applies a committed queue change.
    pub fn apply_queue_change(
        &mut self,
        response: protocol::QueueChangedResponse,
    ) -> Result<ApplyResult, Error> {
        self.queue.apply_change(response.sequence, response.item)
    }

    /// Validates and applies a queue-feed page transactionally.
    pub fn apply_queue_sync(
        &mut self,
        response: protocol::QueueSyncResponse,
    ) -> Result<usize, Error> {
        self.queue.apply_sync(&response)
    }

    /// Applies one unsolicited queue update or correlated queue response.
    ///
    /// Queue changes are accepted independently of command responses. A gap
    /// returns [`ApplyResult::ResyncRequired`] without mutating the cache;
    /// callers should issue [`Self::resume_queue_frame`] and apply the
    /// resulting sync/snapshot before processing later changes.
    pub fn apply_queue_message(&mut self, message: &Message) -> Result<ApplyResult, Error> {
        match message {
            Message::QueueChanged(response) => self.apply_queue_change(response.clone()),
            Message::QueueSnapshot(response) => {
                self.apply_queue_snapshot(response.clone())?;
                Ok(ApplyResult::Applied)
            }
            Message::QueueItemDetail(response) => {
                self.queue.apply_detail(response.clone())?;
                Ok(ApplyResult::Applied)
            }
            Message::QueueSync(response) => {
                if response.snapshot_required {
                    self.apply_queue_sync(response.clone())?;
                    Ok(ApplyResult::ResyncRequired)
                } else {
                    let applied = self.apply_queue_sync(response.clone())?;
                    Ok(if applied == 0 {
                        ApplyResult::Duplicate
                    } else {
                        ApplyResult::Applied
                    })
                }
            }
            _ => Err(protocol_error("message is not a queue update")),
        }
    }

    /// Builds a wire resume command for a request.
    pub fn resume_frame(&self, request_id: RequestId) -> Frame {
        Frame::new(Message::Resume(self.sync.resume(request_id)))
    }

    /// Builds a wire pairing command for a request.
    pub fn pair_frame(&self, request_id: RequestId, code: impl Into<String>) -> Frame {
        pair_frame(request_id, code)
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

    /// Builds a correlated checkpoint command for this session.
    pub fn create_checkpoint_command(
        &self,
        request_id: RequestId,
        label: impl Into<String>,
    ) -> Frame {
        Frame::new(Message::Command(Command::CreateCheckpoint {
            request_id: request_id.into(),
            session_id: self.session_id.into(),
            label: label.into(),
        }))
    }

    /// Builds a correlated complete-session command for this session.
    pub fn complete_session_command(&self, request_id: RequestId) -> Frame {
        Frame::new(Message::Command(Command::CompleteSession {
            request_id: request_id.into(),
            session_id: self.session_id.into(),
        }))
    }

    /// Builds a correlated request for safe configured model-profile metadata.
    pub fn list_model_profiles_command(&self, request_id: RequestId) -> Frame {
        Frame::new(Message::Command(Command::ListModelProfiles {
            request_id: request_id.into(),
            session_id: self.session_id.into(),
        }))
    }

    /// Builds a correlated durable model-profile selection command.
    pub fn select_model_profile_command(
        &self,
        request_id: RequestId,
        profile: impl Into<String>,
    ) -> Frame {
        Frame::new(Message::Command(Command::SelectModelProfile {
            request_id: request_id.into(),
            session_id: self.session_id.into(),
            profile: profile.into(),
        }))
    }

    /// Builds a correlated request to persist and activate an OpenRouter profile.
    pub fn add_openrouter_model_profile_command(
        &self,
        request_id: RequestId,
        profile: impl Into<String>,
        model: impl Into<String>,
        api_key: protocol::ModelProfileApiKey,
    ) -> Frame {
        Frame::new(Message::Command(Command::AddOpenRouterModelProfile {
            request_id: request_id.into(),
            session_id: self.session_id.into(),
            profile: profile.into(),
            model: model.into(),
            api_key,
        }))
    }

    /// Builds a correlated request to persist and activate a provider-tagged
    /// model profile. The API key is transient and is never returned by the
    /// master or stored in session events.
    pub fn add_model_profile_command(
        &self,
        request_id: RequestId,
        profile: impl Into<String>,
        configuration: protocol::ModelProfileConfiguration,
        api_key: protocol::ModelProfileApiKey,
    ) -> Frame {
        Frame::new(Message::Command(Command::AddModelProfile {
            request_id: request_id.into(),
            session_id: self.session_id.into(),
            profile: profile.into(),
            configuration,
            api_key,
        }))
    }

    /// Validates and applies the correlated event returned by a control command.
    ///
    /// # Errors
    ///
    /// Returns a protocol error for mismatched request/session correlation, or
    /// the same replica/store errors as [`Self::apply_received_event`]. The
    /// client remains unchanged when validation or persistence fails.
    ///
    /// The caller owns the deadline. Correlation and event semantics are
    /// validated before the store await. Cancellation before commit leaves the
    /// client unchanged; cancellation during commit makes durable state
    /// uncertain, so reload before retrying. Ordering follows the event log and
    /// no work is detached.
    ///
    /// # Panics
    ///
    /// This method does not panic for malformed correlation, store failures,
    /// deadline expiry, or cancellation.
    pub async fn apply_command_event(
        &mut self,
        request_id: RequestId,
        response: CommandEventResponse,
    ) -> Result<ApplyResult, Error> {
        validate_command_event_response(request_id, &response)?;
        if SessionId::from(response.session_id) != self.session_id {
            return Err(client_core_err!(
                Protocol,
                "command response belongs to another session",
            ));
        }
        self.apply_received_event(response.event).await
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
        let mut replica_preview = self.replica.clone();
        for event in &response.events {
            if preview.ingest(event).map_err(sync_error)? == IngestDecision::Applied {
                let event = replica::from_wire_event(event).map_err(replica_error)?;
                replica_preview.apply(event).map_err(replica_error)?;
            }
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

pub(crate) fn protocol_error(message: &'static str) -> Error {
    client_core_err!(Protocol, message)
}

pub(crate) fn protocol_error_with_source(
    message: &'static str,
    error: impl std::error::Error + Send + Sync + 'static,
) -> Error {
    client_core_err!(Protocol, message, error)
}

fn validate_command_event_response(
    request_id: RequestId,
    response: &CommandEventResponse,
) -> Result<(), Error> {
    Frame::new(Message::CommandEvent(response.clone()))
        .validate()
        .map_err(|error| client_core_err!(Protocol, "command response is invalid", error,))?;
    if RequestId::from(response.request_id) != request_id {
        return Err(client_core_err!(
            Protocol,
            "command response request id does not match",
        ));
    }
    Ok(())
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
        let session_id = SessionId::new().unwrap();
        let store = MemoryStore::default();
        let mut client = Client::from_empty(store, session_id);
        let mut log = EventLog::new(session_id);
        let event = log
            .append(
                id_base::EventId::new().unwrap(),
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

        let frame = client.append_message_command(RequestId::new().unwrap(), "hello");
        assert!(
            matches!(frame.message, Message::Command(Command::AppendMessage { content, .. }) if content == "hello")
        );
    }

    #[runtime_base::tokio::test]
    async fn rejects_a_sync_response_with_an_inconsistent_cursor_before_persisting() {
        let session_id = SessionId::new().unwrap();
        let store = MemoryStore::default();
        let mut client = Client::from_empty(store, session_id);
        let mut log = EventLog::new(session_id);
        let event = log
            .append(
                id_base::EventId::new().unwrap(),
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
    async fn rejects_later_lifecycle_error_before_any_sync_event_is_persisted() {
        let session_id = SessionId::new().unwrap();
        let store = MemoryStore::default();
        let mut client = Client::from_empty(store, session_id);
        let started = event_log::LogEvent::new(
            session_id,
            1,
            id_base::EventId::new().unwrap(),
            Timestamp::from_unix_timestamp(1).unwrap(),
            None,
            EventPayload::SessionStarted,
        )
        .unwrap();
        let invalid_later = event_log::LogEvent::new(
            session_id,
            2,
            id_base::EventId::new().unwrap(),
            Timestamp::from_unix_timestamp(2).unwrap(),
            Some(started.hash()),
            EventPayload::SessionStarted,
        )
        .unwrap();
        let response = SyncResponse {
            session_id: session_id.into(),
            events: vec![
                replica::to_wire_event(&started),
                replica::to_wire_event(&invalid_later),
            ],
            cursor: Cursor {
                next_sequence: 3,
                last_hash: Some(*invalid_later.hash().as_bytes()),
            },
            complete: true,
        };

        let error = client.apply_sync(response).await.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Replica);
        assert!(client.store.0.lock().unwrap().is_empty());
        assert_eq!(client.snapshot().event_count(), 0);
        assert_eq!(client.cursor(), Cursor::beginning());
    }

    #[runtime_base::tokio::test]
    async fn cancelled_store_append_leaves_in_memory_state_uncommitted() {
        let session_id = SessionId::new().unwrap();
        let mut client = Client::from_empty(PendingAppendStore, session_id);
        let mut log = EventLog::new(session_id);
        let event = log
            .append(
                id_base::EventId::new().unwrap(),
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

    fn queue_item(position: u64, revision: u64) -> protocol::WireQueueItemSummary {
        protocol::WireQueueItemSummary {
            item_id: id_base::Id::new_v4().unwrap(),
            session_id: id_base::Id::new_v4().unwrap(),
            request_id: id_base::Id::new_v4().unwrap(),
            kind: protocol::WireQueueItemKind::Message,
            state: protocol::WireQueueItemState::Queued,
            position,
            item_revision: revision,
            queue_revision: revision,
            created_at: protocol::WireTimestamp {
                seconds: 1,
                nanoseconds: 0,
            },
            updated_at: protocol::WireTimestamp {
                seconds: 1,
                nanoseconds: 0,
            },
            terminal_event_sequence: None,
        }
    }

    #[test]
    fn queue_cache_applies_validated_changes_transactionally() {
        let first = queue_item(2, 2);
        let second = queue_item(1, 3);
        let mut cache = QueueCache::default();
        assert_eq!(cache.apply_change(2, first).unwrap(), ApplyResult::Applied);
        let before = cache.clone();
        assert_eq!(
            cache.apply_change(4, second).unwrap(),
            ApplyResult::ResyncRequired
        );
        assert_eq!(cache, before);
    }

    #[runtime_base::tokio::test]
    async fn initializes_created_session_and_applies_correlated_control_events() {
        let request_id = RequestId::new().unwrap();
        let session_id = SessionId::new().unwrap();
        let mut source = EventLog::new(session_id);
        let started = source
            .append(
                id_base::EventId::new().unwrap(),
                Timestamp::from_unix_timestamp(1).unwrap(),
                EventPayload::SessionStarted,
            )
            .unwrap();
        let response = CommandEventResponse {
            request_id: request_id.into(),
            session_id: session_id.into(),
            event: replica::to_wire_event(&started),
        };
        let mut client =
            Client::from_created_response(MemoryStore::default(), request_id, response)
                .await
                .unwrap();
        assert_eq!(client.snapshot().event_count(), 1);

        let checkpoint_request = RequestId::new().unwrap();
        let checkpoint = source
            .append(
                id_base::EventId::new().unwrap(),
                Timestamp::from_unix_timestamp(2).unwrap(),
                EventPayload::Checkpoint {
                    label: "ready".into(),
                },
            )
            .unwrap();
        client
            .apply_command_event(
                checkpoint_request,
                CommandEventResponse {
                    request_id: checkpoint_request.into(),
                    session_id: session_id.into(),
                    event: replica::to_wire_event(&checkpoint),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            client
                .snapshot()
                .checkpoints()
                .first()
                .expect("checkpoint is projected")
                .label(),
            "ready"
        );

        assert!(matches!(
            client
                .create_checkpoint_command(checkpoint_request, "next")
                .message,
            Message::Command(Command::CreateCheckpoint { .. })
        ));
        assert!(matches!(
            client.complete_session_command(checkpoint_request).message,
            Message::Command(Command::CompleteSession { .. })
        ));
    }

    #[runtime_base::tokio::test]
    async fn rejects_mismatched_create_response_before_persistence() {
        let request_id = RequestId::new().unwrap();
        let session_id = SessionId::new().unwrap();
        let event = event_log::LogEvent::new(
            session_id,
            1,
            id_base::EventId::new().unwrap(),
            Timestamp::from_unix_timestamp(1).unwrap(),
            None,
            EventPayload::SessionStarted,
        )
        .unwrap();
        let store = MemoryStore::default();
        let error = Client::from_created_response(
            store,
            request_id,
            CommandEventResponse {
                request_id: RequestId::new().unwrap().into(),
                session_id: session_id.into(),
                event: replica::to_wire_event(&event),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Protocol);
    }
}
