//! Session lifecycle commands: archive, unarchive, delete, title search, title profile.
use crate::prelude::*;

use catalog::{
    Actor, ArchiveSession, IdempotencyOutcome, IdempotentWrite, MasterProfileSelection, PageLimit,
    SessionActivity, SessionAvailability, SessionFilter, SessionIndexEntry, SessionLifecycle,
    TitleSearch, TitleSearchQuery, UnarchiveSession,
};
use id_base::{IdempotencyKey, ProfileId, SessionId};
use observe_base::tracing::warn;
use tokio::time::timeout;

use super::MasterRuntime;
use crate::{
    CommandOutcome,
    delete::{self, DeleteContext},
    digest::{CommandIdentity, reference},
    startup::now,
    supervisor::CloseMode,
};

const ARCHIVE: &str = "archive_session";
const UNARCHIVE: &str = "unarchive_session";

impl MasterRuntime {
    /// Archives a session (S3-3 §8.2). Order: the actor closes its work gate after
    /// checking atomically that nothing is queued, running or awaiting approval; the
    /// catalog commits `archived`; the supervisor then evicts the actor. A session whose
    /// files are unavailable is checked against the index instead. Repeating an archive
    /// keeps the first attribution; a retry with the same key replays the result.
    ///
    /// # Errors
    ///
    /// - `Session` with `SessionBusy{status}`, or `Catalog` with
    ///   `PreconditionFailed{SessionBusy}` for an unavailable session: work remains.
    /// - `Catalog` with `NotFound{Session}` (also for creating and deleting sessions)
    ///   or `IdempotencyConflict`; `Busy`, `Timeout`, `ShuttingDown`.
    ///
    /// # Atomicity and cancellation
    ///
    /// The gate is in memory: a failed commit reopens it, and a crash or a dropped
    /// future before the commit leaves the session active. After the commit the session
    /// is archived even if eviction fails; the next open closes the gate again.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn archive_session(
        &self,
        session_id: SessionId,
        by: Actor,
        key: IdempotencyKey,
    ) -> Result<CommandOutcome<SessionIndexEntry>, Error> {
        let identity = CommandIdentity::new(ARCHIVE)?.field(session_id.as_bytes());
        if let Some(replayed) = self.replay(&identity, by, key, session_id).await? {
            return Ok(replayed);
        }
        let entry = self.get_session(session_id).await?;
        let parts = entry.parts();
        let mut gated = None;
        if parts.lifecycle == SessionLifecycle::Active {
            if parts.availability == SessionAvailability::Ok {
                let actor = self.activate(session_id).await?;
                actor
                    .handle
                    .archive()
                    .await
                    .map_err(|source| Error::session(source, "session refuses archive"))?;
                gated = Some(actor.handle);
            } else {
                SessionActivity::from_index(parts.summary.status, parts.summary.queued)
                    .ensure_archivable()
                    .map_err(|source| Error::catalog(source, "session refuses archive"))?;
            }
        }
        let at = now()?;
        let write = IdempotentWrite {
            claim: identity.claim(reference(by, self.shared.master_id, key), at),
            outcome: session_outcome(session_id)?,
        };
        let command = ArchiveSession { session_id, by, at };
        let committed = self
            .shared
            .call(
                self.shared.store().archive_session(command, write),
                "archive not committed",
            )
            .await;
        let entry = match committed {
            Ok(entry) => entry,
            Err(error) => {
                if let Some(handle) = gated
                    && let Err(reopen) = handle.unarchive().await
                {
                    warn!(session = %session_id, error = %reopen, "work gate not reopened");
                }
                return Err(error);
            }
        };
        self.shared.feeds.bump();
        if gated.is_some() {
            let parts = self.shared.config.parts();
            let bound = parts.actor_shutdown_deadline + parts.store_op_deadline;
            match timeout(bound, self.supervisor.close(session_id, CloseMode::Evict)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    warn!(session = %session_id, error = %error, "archived actor not evicted")
                }
                Err(_elapsed) => {
                    warn!(session = %session_id, "archived actor did not stop in time")
                }
            }
        }
        Ok(CommandOutcome {
            value: entry,
            replayed: false,
        })
    }

    /// Unarchives a session: one catalog transaction, then an open actor's gate reopens.
    ///
    /// # Errors
    ///
    /// `Catalog` with `NotFound{Session}` or `IdempotencyConflict`; `Busy`, `Timeout`.
    ///
    /// # Atomicity and cancellation
    ///
    /// The catalog commit decides; an actor that missed the reopen is refused work by
    /// its stale gate only until it is evicted, so the failure is logged and the actor
    /// is evicted.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn unarchive_session(
        &self,
        session_id: SessionId,
        by: Actor,
        key: IdempotencyKey,
    ) -> Result<CommandOutcome<SessionIndexEntry>, Error> {
        let identity = CommandIdentity::new(UNARCHIVE)?.field(session_id.as_bytes());
        if let Some(replayed) = self.replay(&identity, by, key, session_id).await? {
            return Ok(replayed);
        }
        let write = IdempotentWrite {
            claim: identity.claim(reference(by, self.shared.master_id, key), now()?),
            outcome: session_outcome(session_id)?,
        };
        let entry = self
            .shared
            .call(
                self.shared
                    .store()
                    .unarchive_session(UnarchiveSession { session_id }, write),
                "unarchive not committed",
            )
            .await?;
        self.shared.feeds.bump();
        if let Some(handle) = self.supervisor.peek(session_id).await?
            && let Err(error) = handle.unarchive().await
        {
            warn!(session = %session_id, error = %error, "work gate not reopened; evicting");
            let parts = self.shared.config.parts();
            let bound = parts.actor_shutdown_deadline + parts.store_op_deadline;
            if !matches!(
                timeout(bound, self.supervisor.close(session_id, CloseMode::Evict)).await,
                Ok(Ok(()))
            ) {
                warn!(session = %session_id, "stale actor not evicted");
            }
        }
        Ok(CommandOutcome {
            value: entry,
            replayed: false,
        })
    }

    /// Deletes a session (S3-3 §8.3): catalog tx1 marks it `deleting` (hidden from
    /// feeds), its actor is stopped and retired, the worktree and branch are removed
    /// under `repo(project)` (missing ones are fine), `sessions/<id>` moves to `trash/`,
    /// and catalog tx2 removes the row and writes a tombstone. The janitor purges the
    /// trash. Queued items are discarded with the database.
    ///
    /// # Errors
    ///
    /// - `Catalog` with `PreconditionFailed{SessionBusy}`: an item is running or
    ///   stopping, or an approval is pending.
    /// - `Catalog` with `NotFound{Session}` or `IdempotencyConflict`.
    /// - `Busy` while the same session's delete is running.
    /// - `Workspace`, `Io`, `Timeout`, `ShuttingDown` for a failed step after tx1; the
    ///   session stays hidden and a retry with the same key, or the next start, resumes.
    ///
    /// # Atomicity and cancellation
    ///
    /// Each step is idempotent; a crash or a dropped future after tx1 resumes at the
    /// first step whose result is missing. A retry with the same key replays a finished
    /// delete.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn delete_session(
        &self,
        session_id: SessionId,
        by: Actor,
        key: IdempotencyKey,
    ) -> Result<CommandOutcome<SessionId>, Error> {
        let context = DeleteContext {
            shared: &self.shared,
            resources: &self.resources,
            supervisor: Some(&self.supervisor),
            catalog: Some(&self.catalog),
            deletions: &self.deletions,
            #[cfg(test)]
            fault: self.delete_fault,
        };
        delete::delete_session(&context, session_id, by, key).await
    }

    /// Searches session titles, case-insensitively, over active and (by `filter`)
    /// archived sessions, most recently active first, at most `limit` results.
    ///
    /// # Errors
    ///
    /// `Catalog`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn search_sessions(
        &self,
        query: TitleSearchQuery,
        filter: SessionFilter,
        limit: PageLimit,
    ) -> Result<Vec<SessionIndexEntry>, Error> {
        let search = TitleSearch {
            query,
            filter,
            limit,
        };
        self.shared
            .call(
                self.shared.store().search_sessions(search),
                "sessions not searched",
            )
            .await
    }

    /// The master's title profile; `None` makes titles use each session's default.
    ///
    /// # Errors
    ///
    /// `Catalog`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn title_profile(&self) -> Result<Option<ProfileId>, Error> {
        Ok(self
            .shared
            .call(self.shared.store().load_master(), "master read failed")
            .await?
            .and_then(|master| master.parts().title_profile))
    }

    /// Sets the profile used for automatic titles; `None` falls back to each session's
    /// default profile.
    ///
    /// # Errors
    ///
    /// `Catalog` with `NotFound{Profile}`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn set_title_profile(&self, profile: Option<ProfileId>) -> Result<(), Error> {
        let store = self.shared.store();
        let default_profile = self
            .shared
            .call(store.load_master(), "master read failed")
            .await?
            .and_then(|master| master.parts().default_profile);
        let selection = MasterProfileSelection {
            default_profile,
            title_profile: profile,
        };
        self.shared
            .call(
                store.set_master_profiles(selection),
                "title profile not set",
            )
            .await
            .map(drop)
    }

    /// Replays a finished single-transaction session command with the same key.
    async fn replay(
        &self,
        identity: &CommandIdentity,
        by: Actor,
        key: IdempotencyKey,
        session_id: SessionId,
    ) -> Result<Option<CommandOutcome<SessionIndexEntry>>, Error> {
        let reference = reference(by, self.shared.master_id, key);
        let Some(record) = self
            .shared
            .call(
                self.shared.store().idempotency_lookup(reference),
                "idempotency read failed",
            )
            .await?
        else {
            return Ok(None);
        };
        let (kind, digest) = identity.peek();
        record
            .replay(&kind, &digest)
            .map_err(|source| Error::catalog(source, "replay refused"))?;
        Ok(Some(CommandOutcome {
            value: self.get_session(session_id).await?,
            replayed: true,
        }))
    }
}

fn session_outcome(session_id: SessionId) -> Result<IdempotencyOutcome, Error> {
    IdempotencyOutcome::try_from(session_id.as_bytes().to_vec())
        .map_err(|source| Error::catalog(source, "invalid outcome"))
}
