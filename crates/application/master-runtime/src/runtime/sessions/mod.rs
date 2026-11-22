//! Session commands: create, list, and the commands routed to a session's actor.
use crate::prelude::*;

use catalog::{
    Actor, Page, PageLimit, SessionFilter, SessionIndexEntry, SessionLifecycle, SessionPageCursor,
};
use id_base::{IdempotencyKey, SessionId};
use session_runtime::{
    EnqueueRequest, Enqueued, SetTitleRequest, StatusView, StopAccepted, StopRequest,
    SubscribeRequest, TitleAccepted,
};
use work_queue::Title;

use super::{MasterRuntime, SessionSubscription};
use crate::{CommandOutcome, CreateSession, create, supervisor::Activated};

impl MasterRuntime {
    /// Creates a session: catalog tx1, the session database under `tmp/`, a rename into
    /// `sessions/`, catalog tx2 (S3-3 §8.1). A retry with the same key replays the result.
    ///
    /// # Errors
    ///
    /// `Catalog` with `NotFound{Project}`, `PreconditionFailed{ProjectArchived}`,
    /// `IdempotencyConflict` for a key used with another command, or `Busy` while the
    /// first run is still pending; `SessionStore`, `Io`, `Timeout` for the build.
    ///
    /// # Atomicity and cancellation
    ///
    /// A failure before tx2 rolls the create back; a crash or a dropped future leaves a
    /// hidden `creating` row that the next start finishes or rolls back, so each key
    /// yields at most one session.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn create_session(
        &self,
        command: CreateSession,
        by: Actor,
        key: IdempotencyKey,
    ) -> Result<CommandOutcome<SessionIndexEntry>, Error> {
        create::create_session(
            &self.shared,
            command,
            by,
            key,
            #[cfg(test)]
            self.create_fault,
        )
        .await
    }

    /// Reads a session's index row; `creating` and `deleting` rows read as not found.
    ///
    /// # Errors
    ///
    /// `Catalog` with `NotFound{Session}`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn get_session(&self, session_id: SessionId) -> Result<SessionIndexEntry, Error> {
        let entry = self
            .shared
            .call(
                self.shared.store().get_session(session_id),
                "session read failed",
            )
            .await?;
        match entry.parts().lifecycle {
            SessionLifecycle::Active | SessionLifecycle::Archived(_) => Ok(entry),
            SessionLifecycle::Creating | SessionLifecycle::Deleting(_) => Err(master_runtime_err!(
                Catalog {
                    kind: catalog::ErrorKind::NotFound {
                        entity: catalog::CatalogEntity::Session
                    }
                },
                "session does not exist"
            )),
        }
    }

    /// Pages sessions by last activity.
    ///
    /// # Errors
    ///
    /// `Catalog`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn list_sessions(
        &self,
        filter: SessionFilter,
        after: Option<SessionPageCursor>,
        limit: PageLimit,
    ) -> Result<Page<SessionIndexEntry, SessionPageCursor>, Error> {
        self.shared
            .call(
                self.shared.store().list_sessions(filter, after, limit),
                "sessions not listed",
            )
            .await
    }

    /// Enqueues a work item on the session's actor, opening it if needed.
    ///
    /// # Errors
    ///
    /// `Catalog` for an unknown or archived session, `SessionUnavailable` for a session
    /// whose files cannot be used, `Busy` for a full inbox, and the actor's `Session`
    /// kinds. Nothing is queued on error.
    ///
    /// # Cancellation
    ///
    /// Once routed, the enqueue is durable even if the caller stops waiting.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn enqueue(
        &self,
        session_id: SessionId,
        request: EnqueueRequest,
    ) -> Result<Enqueued, Error> {
        let actor = self.working(session_id).await?;
        actor
            .handle
            .enqueue(request)
            .await
            .map_err(|source| Error::session(source, "enqueue failed"))
    }

    /// Stops running or queued items (S3-1 §2.5).
    ///
    /// # Errors
    ///
    /// As [`Self::enqueue`]; `Session` with `NotFound{Item}` for an unknown item.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn stop(
        &self,
        session_id: SessionId,
        request: StopRequest,
    ) -> Result<StopAccepted, Error> {
        let actor = self.working(session_id).await?;
        actor
            .handle
            .stop(request)
            .await
            .map_err(|source| Error::session(source, "stop failed"))
    }

    /// Renames a session; the index follows through the actor's summary.
    ///
    /// # Errors
    ///
    /// As [`Self::enqueue`].
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn rename_session(
        &self,
        session_id: SessionId,
        title: Title,
        by: Actor,
        key: IdempotencyKey,
    ) -> Result<TitleAccepted, Error> {
        let actor = self.working(session_id).await?;
        let request = SetTitleRequest {
            title,
            by: crate::convert::actor(by),
            key,
        };
        actor
            .handle
            .set_title(request)
            .await
            .map_err(|source| Error::session(source, "rename failed"))
    }

    /// Subscribes to a session: replay from the cursor, then live events, status and
    /// deltas. The actor stays open while the subscription is held.
    ///
    /// # Errors
    ///
    /// As [`Self::enqueue`]; `Session` with `CursorMismatch` for a cursor the session
    /// does not hold.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn subscribe(
        &self,
        session_id: SessionId,
        request: SubscribeRequest,
    ) -> Result<SessionSubscription, Error> {
        let entry = self.get_session(session_id).await?;
        if !matches!(entry.parts().availability, catalog::SessionAvailability::Ok) {
            return Err(Error::unavailable("session files are not available"));
        }
        let actor = self.activate(session_id).await?;
        let inner = actor
            .handle
            .subscribe(request)
            .await
            .map_err(|source| Error::session(source, "subscribe failed"))?;
        Ok(SessionSubscription {
            inner,
            _lease: actor.lease,
        })
    }

    /// The session's current core-derived status, opening its actor if needed.
    ///
    /// # Errors
    ///
    /// As [`Self::subscribe`].
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn session_status(&self, session_id: SessionId) -> Result<StatusView, Error> {
        self.get_session(session_id).await?;
        Ok(self.activate(session_id).await?.handle.status().current())
    }

    /// Clears an unavailable session's failure history and opens it again (`ReopenSession`).
    ///
    /// # Errors
    ///
    /// `SessionUnavailable` when the open fails again; `Catalog` for an unknown session.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn reopen_session(&self, session_id: SessionId) -> Result<(), Error> {
        self.get_session(session_id).await?;
        self.supervisor.reopen(session_id).await.map(drop)
    }

    /// The number of session actors open or opening.
    ///
    /// # Errors
    ///
    /// `ShuttingDown` once the supervisor stopped.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn open_actors(&self) -> Result<usize, Error> {
        self.supervisor.open_actors().await
    }

    pub(super) async fn working(&self, session_id: SessionId) -> Result<Activated, Error> {
        self.get_session(session_id)
            .await?
            .ensure_accepts_work()
            .map_err(|source| Error::catalog(source, "session refuses work"))?;
        self.activate(session_id).await
    }

    pub(super) async fn activate(&self, session_id: SessionId) -> Result<Activated, Error> {
        self.supervisor.activate(session_id).await
    }
}
