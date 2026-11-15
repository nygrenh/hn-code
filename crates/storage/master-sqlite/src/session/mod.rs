//! The session index: lifecycle commands, guarded summary updates and reads.
use crate::prelude::*;

use catalog::{
    AdoptSession, Archival, ArchiveSession, BootEpoch, CreateSessionBegin, CreateSessionFinish,
    DeleteRequest, DeleteSessionBegin, DeleteSessionFinish, IdempotentWrite, IndexUpdate,
    IndexUpdateDrop, IndexUpdateOutcome, SessionActivity, SessionAvailability, SessionIndexEntry,
    SessionLifecycle, Tombstone, TombstoneTarget, UnarchiveSession,
};
use id_base::SessionId;

use crate::{
    error::not_found,
    feed::insert_tombstone,
    idempotency::{
        complete_linked, complete_pending, discard_linked, record_pending, record_write,
    },
    master::{peek_seq, take_seq},
    project,
};

pub(crate) use read::{attention_after, sessions_after};

use read::load_required;
use write::{
    NewRow, availability_columns, finish_create, insert, store_index_update, store_lifecycle,
};

mod read;
mod row;
mod write;

const ENTITY: CatalogEntity = CatalogEntity::Session;

impl SqliteMasterStore {
    pub(crate) async fn abandon_session_create(&self, session_id: SessionId) -> StoreResult<()> {
        let mut tx = self.begin_write().await?;
        let session_id_arg = session_id.as_bytes().as_slice();
        let deleted = sqlx::query!(
            "DELETE FROM sessions WHERE session_id = ?1 AND lifecycle = 'creating'",
            session_id_arg,
        )
        .execute(&mut *tx)
        .await
        .sql(ENTITY)?;
        if deleted.rows_affected() == 0 {
            return Err(not_found(ENTITY));
        }
        discard_linked(&mut tx, session_id).await?;
        tx.commit().await.sql(ENTITY)
    }

    pub(crate) async fn adopt_session(
        &self,
        command: AdoptSession,
    ) -> StoreResult<SessionIndexEntry> {
        let mut tx = self.begin_write().await?;
        project::load_required(&mut tx, command.project_id).await?;
        let seq = take_seq(&mut tx).await?;
        let row = NewRow {
            created_at: command.created_at,
            created_by: command.created_by,
            lifecycle: "active",
            project_id: command.project_id,
            session_id: command.session_id,
            summary: &command.summary,
        };
        insert(&mut tx, row, seq).await?;
        let entry = load_required(&mut tx, command.session_id).await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(entry)
    }

    pub(crate) async fn apply_index_update(
        &self,
        update: IndexUpdate,
    ) -> StoreResult<IndexUpdateOutcome> {
        let mut tx = self.begin_write().await?;
        let mut entry = load_required(&mut tx, update.session_id()).await?;
        // The write lock is held, so the peeked seq is the one `take_seq` returns.
        let seq = peek_seq(&mut tx).await?;
        let outcome = entry.apply_update(update, seq)?;
        if matches!(outcome, IndexUpdateOutcome::Applied(_)) {
            take_seq(&mut tx).await?;
            if !store_index_update(&mut tx, entry.parts()).await? {
                return Ok(IndexUpdateOutcome::Dropped(IndexUpdateDrop::Stale));
            }
            tx.commit().await.sql(ENTITY)?;
        }
        Ok(outcome)
    }

    pub(crate) async fn archive_session(
        &self,
        command: ArchiveSession,
        write: IdempotentWrite,
    ) -> StoreResult<SessionIndexEntry> {
        let archival = Archival {
            at: command.at,
            by: command.by,
        };
        self.transition(command.session_id, write, |lifecycle| {
            lifecycle.archive(archival)
        })
        .await
    }

    pub(crate) async fn create_session_begin(
        &self,
        command: CreateSessionBegin,
    ) -> StoreResult<SessionIndexEntry> {
        let mut tx = self.begin_write().await?;
        record_pending(&mut tx, &command.claim, command.session_id).await?;
        project::load_required(&mut tx, command.project_id)
            .await?
            .ensure_open()?;
        let seq = take_seq(&mut tx).await?;
        let row = NewRow {
            created_at: command.created_at,
            created_by: command.created_by,
            lifecycle: "creating",
            project_id: command.project_id,
            session_id: command.session_id,
            summary: &command.summary,
        };
        insert(&mut tx, row, seq).await?;
        let entry = load_required(&mut tx, command.session_id).await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(entry)
    }

    pub(crate) async fn create_session_finish(
        &self,
        command: CreateSessionFinish,
    ) -> StoreResult<SessionIndexEntry> {
        let mut tx = self.begin_write().await?;
        let current = load_required(&mut tx, command.session_id).await?;
        if current.parts().lifecycle != SessionLifecycle::Creating {
            return Err(not_found(ENTITY));
        }
        complete_pending(&mut tx, &command.completion, command.session_id).await?;
        let seq = take_seq(&mut tx).await?;
        finish_create(&mut tx, command.session_id, &command.summary, seq).await?;
        let entry = load_required(&mut tx, command.session_id).await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(entry)
    }

    pub(crate) async fn delete_session_begin(
        &self,
        command: DeleteSessionBegin,
    ) -> StoreResult<SessionIndexEntry> {
        let mut tx = self.begin_write().await?;
        record_pending(&mut tx, &command.claim, command.session_id).await?;
        let current = load_required(&mut tx, command.session_id).await?;
        let parts = current.parts();
        let request = DeleteRequest {
            at: command.at,
            by: command.by,
        };
        let next = parts.lifecycle.delete(request)?;
        if next == parts.lifecycle {
            // A repeat keeps the first request; its record shares the running deletion.
            tx.commit().await.sql(ENTITY)?;
            return Ok(current);
        }
        SessionActivity::from_index(parts.summary.status, parts.summary.queued)
            .ensure_deletable()?;
        let seq = take_seq(&mut tx).await?;
        store_lifecycle(&mut tx, command.session_id, next, seq).await?;
        let entry = load_required(&mut tx, command.session_id).await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(entry)
    }

    pub(crate) async fn delete_session_finish(
        &self,
        command: DeleteSessionFinish,
    ) -> StoreResult<Tombstone> {
        let mut tx = self.begin_write().await?;
        let current = load_required(&mut tx, command.session_id).await?;
        if !matches!(current.parts().lifecycle, SessionLifecycle::Deleting(_)) {
            return Err(not_found(ENTITY));
        }
        complete_linked(
            &mut tx,
            &command.outcome,
            command.removed_at,
            command.session_id,
        )
        .await?;
        let session_id_arg = command.session_id.as_bytes().as_slice();
        sqlx::query!("DELETE FROM sessions WHERE session_id = ?1", session_id_arg,)
            .execute(&mut *tx)
            .await
            .sql(ENTITY)?;
        let tombstone = insert_tombstone(
            &mut tx,
            TombstoneTarget::Session(command.session_id),
            command.removed_at,
            command.removed_by,
        )
        .await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(tombstone)
    }

    pub(crate) async fn set_session_availability(
        &self,
        session_id: SessionId,
        availability: SessionAvailability,
    ) -> StoreResult<SessionIndexEntry> {
        let mut tx = self.begin_write().await?;
        load_required(&mut tx, session_id).await?;
        let seq = take_seq(&mut tx).await?.get();
        let (text, reason) = availability_columns(&availability);
        let session_id_arg = session_id.as_bytes().as_slice();
        sqlx::query!(
            "UPDATE sessions SET availability = ?2, availability_reason = ?3, change_seq = ?4
             WHERE session_id = ?1",
            session_id_arg,
            text,
            reason,
            seq,
        )
        .execute(&mut *tx)
        .await
        .sql(ENTITY)?;
        let entry = load_required(&mut tx, session_id).await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(entry)
    }

    pub(crate) async fn set_session_open_epoch(
        &self,
        session_id: SessionId,
        epoch: Option<BootEpoch>,
    ) -> StoreResult<()> {
        let mut tx = self.begin_write().await?;
        let epoch = epoch.map(BootEpoch::get);
        let session_id_arg = session_id.as_bytes().as_slice();
        let updated = sqlx::query!(
            "UPDATE sessions SET open_epoch = ?2 WHERE session_id = ?1",
            session_id_arg,
            epoch,
        )
        .execute(&mut *tx)
        .await
        .sql(ENTITY)?;
        if updated.rows_affected() == 0 {
            return Err(not_found(ENTITY));
        }
        tx.commit().await.sql(ENTITY)
    }

    pub(crate) async fn unarchive_session(
        &self,
        command: UnarchiveSession,
        write: IdempotentWrite,
    ) -> StoreResult<SessionIndexEntry> {
        self.transition(command.session_id, write, SessionLifecycle::unarchive)
            .await
    }

    /// Applies a lifecycle rule; a transition that changes nothing takes no seq.
    async fn transition(
        &self,
        session_id: SessionId,
        write: IdempotentWrite,
        rule: impl FnOnce(SessionLifecycle) -> Result<SessionLifecycle, catalog::Error>,
    ) -> StoreResult<SessionIndexEntry> {
        let mut tx = self.begin_write().await?;
        record_write(&mut tx, &write).await?;
        let current = load_required(&mut tx, session_id).await?;
        let next = rule(current.parts().lifecycle)?;
        if next == current.parts().lifecycle {
            tx.commit().await.sql(ENTITY)?;
            return Ok(current);
        }
        let seq = take_seq(&mut tx).await?;
        store_lifecycle(&mut tx, session_id, next, seq).await?;
        let entry = load_required(&mut tx, session_id).await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(entry)
    }
}
