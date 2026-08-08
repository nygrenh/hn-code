#![forbid(unsafe_code)]

use id_base::Id;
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApplyResult {
    Applied,
    Duplicate,
}

pub struct Client<S> {
    session_id: Id,
    store: S,
    replica: Replica,
    sync: SyncState,
}

impl<S: ReplicaStore> Client<S> {
    pub async fn load(store: S, session_id: Id) -> Result<Self, Error> {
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

    pub fn from_empty(store: S, session_id: Id) -> Self {
        Self {
            session_id,
            store,
            replica: Replica::new(session_id),
            sync: SyncState::new(session_id),
        }
    }

    pub fn session_id(&self) -> Id {
        self.session_id
    }

    pub fn snapshot(&self) -> ReplicaSnapshot {
        self.replica.snapshot()
    }

    pub fn cursor(&self) -> Cursor {
        self.sync.cursor()
    }

    pub fn resume_frame(&self, request_id: Id) -> Frame {
        Frame::new(Message::Resume(self.sync.resume(request_id)))
    }

    pub fn pair_frame(&self, request_id: Id, code: impl Into<String>) -> Frame {
        Frame::new(Message::Command(Command::Pair {
            request_id,
            code: code.into(),
        }))
    }

    pub fn append_message_command(&self, request_id: Id, content: impl Into<String>) -> Frame {
        Frame::new(Message::Command(Command::AppendMessage {
            request_id,
            session_id: self.session_id,
            content: content.into(),
        }))
    }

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

    pub async fn apply_sync(&mut self, response: SyncResponse) -> Result<usize, Error> {
        if response.session_id != self.session_id {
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

fn store_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    client_core_err!(Store, "client replica store failed", error,)
}

fn sync_error(error: sync::Error) -> Error {
    client_core_err!(Sync, "client sync state rejected an event", error,)
}

fn replica_error(error: replica::Error) -> Error {
    client_core_err!(Replica, "client replica rejected an event", error,)
}

pub mod prelude {
    pub use crate::{ApplyResult, Client, Error, ErrorKind};
}

pub mod re_exports {
    pub use protocol::{Command, Cursor, Frame, Message, SyncResponse, WireEvent};
    pub use replica::{ReplicaSnapshot, ReplicaStore};
}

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
            _session_id: Id,
        ) -> BoxFuture<'a, Result<Vec<event_log::LogEvent>, Self::Error>> {
            Box::pin(async move { Ok(self.0.lock().unwrap().clone()) })
        }

        fn append<'a>(
            &'a self,
            _session_id: Id,
            events: Vec<event_log::LogEvent>,
        ) -> BoxFuture<'a, Result<(), Self::Error>> {
            Box::pin(async move {
                self.0.lock().unwrap().extend(events);
                Ok(())
            })
        }
    }

    #[runtime_base::tokio::test]
    async fn applies_event_and_issues_protocol_command() {
        let session_id = Id::new_v4();
        let store = MemoryStore::default();
        let mut client = Client::from_empty(store, session_id);
        let mut log = EventLog::new(session_id);
        let event = log
            .append(
                Id::new_v4(),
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
        assert_eq!(client.snapshot().event_count, 1);

        let frame = client.append_message_command(Id::new_v4(), "hello");
        assert!(
            matches!(frame.message, Message::Command(Command::AppendMessage { content, .. }) if content == "hello")
        );
    }

    #[runtime_base::tokio::test]
    async fn rejects_a_sync_response_with_an_inconsistent_cursor_before_persisting() {
        let session_id = Id::new_v4();
        let store = MemoryStore::default();
        let mut client = Client::from_empty(store, session_id);
        let mut log = EventLog::new(session_id);
        let event = log
            .append(
                Id::new_v4(),
                Timestamp::from_unix_timestamp(1).unwrap(),
                EventPayload::SessionStarted,
            )
            .unwrap();

        let response = SyncResponse {
            session_id,
            events: vec![replica::to_wire_event(&event)],
            cursor: Cursor {
                next_sequence: 99,
                last_hash: Some(*event.hash().as_bytes()),
            },
            complete: true,
        };
        let error = client.apply_sync(response).await.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Sync);
        assert_eq!(client.snapshot().event_count, 0);
        assert_eq!(client.cursor(), Cursor::beginning());
    }
}
