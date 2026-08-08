#![forbid(unsafe_code)]

use event_log::EventPayload;
use id_base::Id;
use session::{EventInput, Session, SessionId, SessionRepository, SessionSnapshot};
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
}

fn invalid_request(error: session::Error) -> Error {
    master_services_err!(InvalidRequest, "session request is invalid", error,)
}

fn repository_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    master_services_err!(Repository, "session repository operation failed", error,)
}

pub mod prelude {
    pub use crate::{Error, ErrorKind, MasterService};
}

pub mod re_exports {
    pub use session::{SessionRepository, SessionSnapshot};
}

#[cfg(test)]
mod tests {
    use super::*;
    use base::BoxFuture;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemoryRepository {
        session: Mutex<Option<Session>>,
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
