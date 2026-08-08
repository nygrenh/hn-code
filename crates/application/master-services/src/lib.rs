#![forbid(unsafe_code)]

use event_log::EventPayload;
use id_base::Id;
use session::{EventInput, IdempotencyKey, Session, SessionId, SessionRepository, SessionSnapshot};
use time_base::Timestamp;

error_base::define_error!(
    Error,
    ErrorKind,
    master_services_err {
        Repository,
        InvalidRequest
    }
);

#[derive(Clone)]
pub struct MasterService<R> {
    repository: std::sync::Arc<R>,
}

impl<R> MasterService<R> {
    pub fn new(repository: R) -> Self {
        Self {
            repository: std::sync::Arc::new(repository),
        }
    }

    pub fn from_shared(repository: std::sync::Arc<R>) -> Self {
        Self { repository }
    }
}

impl<R> MasterService<R>
where
    R: SessionRepository,
{
    pub async fn start_session(
        &self,
        session_id: SessionId,
        project_id: Id,
        created_at: Timestamp,
    ) -> Result<SessionSnapshot, Error> {
        let session = Session::new(session_id, project_id, created_at).map_err(invalid_request)?;
        let snapshot = session.snapshot();
        self.repository
            .create(session)
            .await
            .map_err(repository_error)?;
        Ok(snapshot)
    }

    pub async fn session(&self, session_id: SessionId) -> Result<SessionSnapshot, Error> {
        let session = self
            .repository
            .load(session_id)
            .await
            .map_err(repository_error)?
            .ok_or_else(|| master_services_err!(InvalidRequest, "session does not exist"))?;
        Ok(session.snapshot())
    }

    pub async fn append_message(
        &self,
        session_id: SessionId,
        occurred_at: Timestamp,
        content: impl Into<String>,
    ) -> Result<SessionSnapshot, Error> {
        self.append(
            session_id,
            EventInput::new(
                occurred_at,
                EventPayload::Message {
                    content: content.into(),
                },
            ),
        )
        .await
    }

    pub async fn append_message_event(
        &self,
        session_id: SessionId,
        occurred_at: Timestamp,
        content: impl Into<String>,
    ) -> Result<event_log::LogEvent, Error> {
        self.append_event(
            session_id,
            EventInput::new(
                occurred_at,
                EventPayload::Message {
                    content: content.into(),
                },
            ),
        )
        .await
    }

    pub async fn append_message_command(
        &self,
        session_id: SessionId,
        request_id: Id,
        command_identity: [u8; 32],
        occurred_at: Timestamp,
        content: impl Into<String>,
    ) -> Result<CommandOutcome, Error> {
        self.append_idempotent(
            session_id,
            IdempotencyKey::new(request_id, command_identity),
            EventInput::new(
                occurred_at,
                EventPayload::Message {
                    content: content.into(),
                },
            ),
        )
        .await
    }

    pub async fn create_checkpoint(
        &self,
        session_id: SessionId,
        occurred_at: Timestamp,
        label: impl Into<String>,
    ) -> Result<SessionSnapshot, Error> {
        self.append(
            session_id,
            EventInput::new(
                occurred_at,
                EventPayload::Checkpoint {
                    label: label.into(),
                },
            ),
        )
        .await
    }

    pub async fn create_checkpoint_event(
        &self,
        session_id: SessionId,
        occurred_at: Timestamp,
        label: impl Into<String>,
    ) -> Result<event_log::LogEvent, Error> {
        self.append_event(
            session_id,
            EventInput::new(
                occurred_at,
                EventPayload::Checkpoint {
                    label: label.into(),
                },
            ),
        )
        .await
    }

    pub async fn create_checkpoint_command(
        &self,
        session_id: SessionId,
        request_id: Id,
        command_identity: [u8; 32],
        occurred_at: Timestamp,
        label: impl Into<String>,
    ) -> Result<CommandOutcome, Error> {
        self.append_idempotent(
            session_id,
            IdempotencyKey::new(request_id, command_identity),
            EventInput::new(
                occurred_at,
                EventPayload::Checkpoint {
                    label: label.into(),
                },
            ),
        )
        .await
    }

    pub async fn complete_session(
        &self,
        session_id: SessionId,
        occurred_at: Timestamp,
    ) -> Result<SessionSnapshot, Error> {
        self.append(
            session_id,
            EventInput::new(occurred_at, EventPayload::SessionCompleted),
        )
        .await
    }

    pub async fn complete_session_event(
        &self,
        session_id: SessionId,
        occurred_at: Timestamp,
    ) -> Result<event_log::LogEvent, Error> {
        self.append_event(
            session_id,
            EventInput::new(occurred_at, EventPayload::SessionCompleted),
        )
        .await
    }

    pub async fn complete_session_command(
        &self,
        session_id: SessionId,
        request_id: Id,
        command_identity: [u8; 32],
        occurred_at: Timestamp,
    ) -> Result<CommandOutcome, Error> {
        self.append_idempotent(
            session_id,
            IdempotencyKey::new(request_id, command_identity),
            EventInput::new(occurred_at, EventPayload::SessionCompleted),
        )
        .await
    }

    pub async fn events(&self, session_id: SessionId) -> Result<Vec<event_log::LogEvent>, Error> {
        let session = self
            .repository
            .load(session_id)
            .await
            .map_err(repository_error)?
            .ok_or_else(|| master_services_err!(InvalidRequest, "session does not exist"))?;
        Ok(session.events().to_vec())
    }

    async fn append(
        &self,
        session_id: SessionId,
        input: EventInput,
    ) -> Result<SessionSnapshot, Error> {
        let session = self
            .repository
            .append(session_id, input)
            .await
            .map_err(repository_error)?;
        Ok(session.snapshot())
    }

    async fn append_event(
        &self,
        session_id: SessionId,
        input: EventInput,
    ) -> Result<event_log::LogEvent, Error> {
        let session = self
            .repository
            .append(session_id, input)
            .await
            .map_err(repository_error)?;
        session
            .events()
            .last()
            .cloned()
            .ok_or_else(|| master_services_err!(Repository, "repository returned an empty session"))
    }

    async fn append_idempotent(
        &self,
        session_id: SessionId,
        key: IdempotencyKey,
        input: EventInput,
    ) -> Result<CommandOutcome, Error> {
        let result = self
            .repository
            .append_idempotent(session_id, key, input)
            .await
            .map_err(repository_error)?;
        Ok(CommandOutcome {
            event: result.event,
            replayed: result.replayed,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandOutcome {
    pub event: event_log::LogEvent,
    pub replayed: bool,
}

fn invalid_request(error: session::Error) -> Error {
    master_services_err!(InvalidRequest, "session request is invalid", error,)
}

fn repository_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    master_services_err!(Repository, "session repository operation failed", error,)
}

pub mod prelude {
    pub use crate::{CommandOutcome, Error, ErrorKind, MasterService};
}

pub mod re_exports {
    pub use session::{SessionRepository, SessionSnapshot};
}

#[cfg(test)]
mod tests {
    use super::*;
    use base::BoxFuture;
    use std::collections::HashMap;
    use std::sync::Mutex;

    type StoredIdempotencyKey = (SessionId, Id);

    #[derive(Default)]
    struct MemoryRepository {
        session: Mutex<Option<Session>>,
        idempotency: Mutex<HashMap<StoredIdempotencyKey, ([u8; 32], u64)>>,
    }

    impl SessionRepository for MemoryRepository {
        type Error = std::io::Error;

        fn create<'a>(&'a self, session: Session) -> BoxFuture<'a, Result<(), Self::Error>> {
            Box::pin(async move {
                let mut stored = self.session.lock().unwrap();
                if stored.is_some() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        "session exists",
                    ));
                }
                *stored = Some(session);
                Ok(())
            })
        }

        fn load<'a>(
            &'a self,
            _session_id: SessionId,
        ) -> BoxFuture<'a, Result<Option<Session>, Self::Error>> {
            Box::pin(async move { Ok(self.session.lock().unwrap().clone()) })
        }

        fn append<'a>(
            &'a self,
            _session_id: SessionId,
            input: EventInput,
        ) -> BoxFuture<'a, Result<Session, Self::Error>> {
            Box::pin(async move {
                let mut stored = self.session.lock().unwrap();
                let session = stored.as_mut().ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::NotFound, "session missing")
                })?;
                session
                    .append(input)
                    .map_err(|error| std::io::Error::other(error.to_string()))?;
                Ok(session.clone())
            })
        }

        fn append_idempotent<'a>(
            &'a self,
            session_id: SessionId,
            key: IdempotencyKey,
            input: EventInput,
        ) -> BoxFuture<'a, Result<session::AppendResult, Self::Error>> {
            Box::pin(async move {
                let mut stored = self.session.lock().unwrap();
                let session = stored.as_mut().ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::NotFound, "session missing")
                })?;
                let mut idempotency = self.idempotency.lock().unwrap();
                if let Some((identity, sequence)) = idempotency.get(&(session_id, key.request_id)) {
                    if *identity != key.command_identity {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::AlreadyExists,
                            "request ID was reused for a different command",
                        ));
                    }
                    let event = session
                        .events()
                        .iter()
                        .find(|event| event.sequence() == *sequence)
                        .cloned()
                        .ok_or_else(|| std::io::Error::other("idempotency event missing"))?;
                    return Ok(session::AppendResult {
                        session: session.clone(),
                        event,
                        replayed: true,
                    });
                }
                let before = session.events().len();
                session
                    .append(input)
                    .map_err(|error| std::io::Error::other(error.to_string()))?;
                let event = session.events().last().cloned().unwrap();
                if event.sequence() != (before as u64) + 1 {
                    return Err(std::io::Error::other("unexpected event sequence"));
                }
                idempotency.insert(
                    (session_id, key.request_id),
                    (key.command_identity, event.sequence()),
                );
                Ok(session::AppendResult {
                    session: session.clone(),
                    event,
                    replayed: false,
                })
            })
        }
    }

    #[runtime_base::tokio::test]
    async fn orchestrates_session_creation_and_events_through_port() {
        let service = MasterService::new(MemoryRepository::default());
        let session_id = Id::new_v4();
        let snapshot = service
            .start_session(
                session_id,
                Id::new_v4(),
                Timestamp::from_unix_timestamp(1).unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(snapshot.event_count, 1);

        let snapshot = service
            .append_message(
                session_id,
                Timestamp::from_unix_timestamp(2).unwrap(),
                "hello",
            )
            .await
            .unwrap();
        assert_eq!(snapshot.event_count, 2);
        let snapshot = service
            .create_checkpoint(
                session_id,
                Timestamp::from_unix_timestamp(3).unwrap(),
                "safe",
            )
            .await
            .unwrap();

        assert_eq!(snapshot.event_count, 3);
        assert_eq!(snapshot.messages, vec!["hello"]);
        assert_eq!(snapshot.checkpoints[0].label, "safe");
    }
}
