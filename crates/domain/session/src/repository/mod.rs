use crate::{AppendResult, EventInput, IdempotencyKey, Session, SessionId};
use base::BoxFuture;

pub trait SessionRepository: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    fn create<'a>(&'a self, session: Session) -> BoxFuture<'a, Result<(), Self::Error>>;

    fn load<'a>(
        &'a self,
        session_id: SessionId,
    ) -> BoxFuture<'a, Result<Option<Session>, Self::Error>>;

    fn append<'a>(
        &'a self,
        session_id: SessionId,
        input: EventInput,
    ) -> BoxFuture<'a, Result<Session, Self::Error>>;

    fn append_idempotent<'a>(
        &'a self,
        session_id: SessionId,
        key: IdempotencyKey,
        input: EventInput,
    ) -> BoxFuture<'a, Result<AppendResult, Self::Error>>;
}
