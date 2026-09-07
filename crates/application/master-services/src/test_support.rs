//! Shared in-memory [`SessionRepository`] test double, used by this crate's
//! own unit tests and by [`crate::queue`]'s tests.
use crate::prelude::*;
use base::BoxFuture;
use event_log::EventPayload;
use id_base::{CommandIdentity, RequestId};
use session::{
    CreateResult, EventInput, ExecutionAttemptReservation, IdempotencyKey,
    MAX_SESSION_EVENT_PAGE_EVENTS, Session, SessionEventPage, SessionId, SessionRepository,
};
use std::collections::HashMap;
use std::sync::Mutex;

type StoredIdempotencyKey = (SessionId, RequestId);

#[derive(Default)]
pub struct MemoryRepository {
    session: Mutex<Option<Session>>,
    creation: Mutex<Option<(RequestId, CommandIdentity)>>,
    idempotency: Mutex<HashMap<StoredIdempotencyKey, (CommandIdentity, u64)>>,
    execution_attempts: Mutex<HashMap<StoredIdempotencyKey, CommandIdentity>>,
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

    fn load_created<'a>(
        &'a self,
        key: IdempotencyKey,
    ) -> BoxFuture<'a, Result<Option<CreateResult>, Self::Error>> {
        Box::pin(async move {
            let creation = self.creation.lock().unwrap();
            let Some((request_id, identity)) = *creation else {
                return Ok(None);
            };
            if request_id != key.request_id() || identity != key.command_identity() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "session creation request conflict",
                ));
            }
            let session = self
                .session
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| std::io::Error::other("created session missing"))?;
            Ok(Some(CreateResult::new(session, true)))
        })
    }

    fn create_idempotent<'a>(
        &'a self,
        session: Session,
        key: IdempotencyKey,
    ) -> BoxFuture<'a, Result<CreateResult, Self::Error>> {
        Box::pin(async move {
            let mut creation = self.creation.lock().unwrap();
            let mut stored = self.session.lock().unwrap();
            if let Some((request_id, identity)) = *creation {
                if request_id != key.request_id() || identity != key.command_identity() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        "session creation request conflict",
                    ));
                }
                return stored
                    .clone()
                    .map(|session| CreateResult::new(session, true))
                    .ok_or_else(|| std::io::Error::other("created session missing"));
            }
            if stored.is_some() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "session exists",
                ));
            }
            *stored = Some(session.clone());
            *creation = Some((key.request_id(), key.command_identity()));
            Ok(CreateResult::new(session, false))
        })
    }

    fn load<'a>(
        &'a self,
        _session_id: SessionId,
    ) -> BoxFuture<'a, Result<Option<Session>, Self::Error>> {
        Box::pin(async move { Ok(self.session.lock().unwrap().clone()) })
    }

    fn load_page<'a>(
        &'a self,
        _session_id: SessionId,
        next_sequence: u64,
        page_events: usize,
    ) -> BoxFuture<'a, Result<Option<SessionEventPage>, Self::Error>> {
        Box::pin(async move {
            if next_sequence == 0 || page_events == 0 || page_events > MAX_SESSION_EVENT_PAGE_EVENTS
            {
                return Err(std::io::Error::other("invalid event page request"));
            }
            let session = self.session.lock().unwrap();
            let Some(session) = session.as_ref() else {
                return Ok(None);
            };
            let events = session.events();
            let persisted_last_sequence = events.last().map_or(0, |event| event.sequence());
            let persisted_end = persisted_last_sequence
                .checked_add(1)
                .ok_or_else(|| std::io::Error::other("event sequence overflowed"))?;
            if next_sequence > persisted_end {
                return Err(std::io::Error::other("event page cursor is ahead"));
            }
            let cursor_hash = if next_sequence == 1 {
                None
            } else {
                events
                    .get((next_sequence - 2) as usize)
                    .map(event_log::LogEvent::hash)
            };
            let start = (next_sequence - 1) as usize;
            let mut page_events_vec: Vec<_> = events.iter().skip(start).cloned().collect();
            let has_more = page_events_vec.len() > page_events;
            if has_more {
                page_events_vec.truncate(page_events);
            }
            SessionEventPage::new(
                page_events_vec,
                persisted_last_sequence,
                cursor_hash,
                has_more,
            )
            .map(Some)
            .map_err(std::io::Error::other)
        })
    }

    fn list_sessions<'a>(
        &'a self,
        _after: Option<SessionId>,
        _page_sessions: usize,
    ) -> BoxFuture<'a, Result<session::SessionListPage, Self::Error>> {
        Box::pin(async move {
            session::SessionListPage::new(Vec::new(), false).map_err(std::io::Error::other)
        })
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
            session.append(input).map_err(std::io::Error::other)?;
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
            if let Some((identity, sequence)) = idempotency.get(&(session_id, key.request_id())) {
                if *identity != key.command_identity() {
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
                return Ok(session::AppendResult::new(session.clone(), event, true));
            }
            let before = session.events().len();
            session.append(input).map_err(std::io::Error::other)?;
            let event = session.events().last().cloned().unwrap();
            if event.sequence() != (before as u64) + 1 {
                return Err(std::io::Error::other("unexpected event sequence"));
            }
            idempotency.insert(
                (session_id, key.request_id()),
                (key.command_identity(), event.sequence()),
            );
            Ok(session::AppendResult::new(session.clone(), event, false))
        })
    }

    fn reserve_execution_attempt<'a>(
        &'a self,
        session_id: SessionId,
        key: IdempotencyKey,
    ) -> BoxFuture<'a, Result<ExecutionAttemptReservation, Self::Error>> {
        Box::pin(async move {
            if self.session.lock().unwrap().is_none() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "session missing",
                ));
            }
            let request = (session_id, key.request_id());
            if self.idempotency.lock().unwrap().contains_key(&request) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "execution request already has a committed command",
                ));
            }
            let mut attempts = self.execution_attempts.lock().unwrap();
            match attempts.get(&request) {
                Some(identity) if *identity == key.command_identity() => {
                    Ok(ExecutionAttemptReservation::Existing)
                }
                Some(_) => Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "execution request was reused for a different command",
                )),
                None => {
                    attempts.insert(request, key.command_identity());
                    Ok(ExecutionAttemptReservation::New)
                }
            }
        })
    }

    fn load_command_identity<'a>(
        &'a self,
        session_id: SessionId,
        request_id: RequestId,
    ) -> BoxFuture<'a, Result<Option<CommandIdentity>, Self::Error>> {
        Box::pin(async move {
            Ok(self
                .idempotency
                .lock()
                .unwrap()
                .get(&(session_id, request_id))
                .map(|value| value.0))
        })
    }

    fn load_assistant_response<'a>(
        &'a self,
        session_id: SessionId,
        request_id: RequestId,
    ) -> BoxFuture<'a, Result<Option<event_log::LogEvent>, Self::Error>> {
        Box::pin(async move {
            let stored = self.session.lock().unwrap();
            let session = stored.as_ref().ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotFound, "session missing")
            })?;
            if !self
                .idempotency
                .lock()
                .unwrap()
                .contains_key(&(session_id, request_id))
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "message request missing",
                ));
            }
            Ok(session
                .events()
                .iter()
                .find(|event| {
                    matches!(
                        event.payload(),
                        EventPayload::AssistantResponse(response)
                            if response.request_id() == request_id
                    )
                })
                .cloned())
        })
    }

    fn append_assistant_response<'a>(
        &'a self,
        session_id: SessionId,
        request_id: RequestId,
        input: EventInput,
    ) -> BoxFuture<'a, Result<session::AppendResult, Self::Error>> {
        Box::pin(async move {
            let mut stored = self.session.lock().unwrap();
            let session = stored.as_mut().ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotFound, "session missing")
            })?;
            if !self
                .idempotency
                .lock()
                .unwrap()
                .contains_key(&(session_id, request_id))
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "message request missing",
                ));
            }
            if let Some(event) = session
                .events()
                .iter()
                .find(|event| {
                    matches!(
                        event.payload(),
                        EventPayload::AssistantResponse(response)
                            if response.request_id() == request_id
                    )
                })
                .cloned()
            {
                return Ok(session::AppendResult::new(session.clone(), event, true));
            }
            let event = session.append(input).map_err(std::io::Error::other)?;
            Ok(session::AppendResult::new(session.clone(), event, false))
        })
    }
}
