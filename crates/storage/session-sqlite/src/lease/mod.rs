//! The `actor_lease` singleton: acquire, the fence check of every write, clean close.
use crate::prelude::*;

use session::{ActorInstance, Fence, Lease};

use crate::{
    SqliteSessionDb,
    columns::{flag_from, int, int_from},
    error::{corrupt, fence_lost},
};

const ENTITY: SessionEntity = SessionEntity::Session;

/// Inserts the fence-0 clean lease of a new session.
pub(crate) async fn insert_lease(conn: &mut SqliteConnection) -> StoreResult<()> {
    sqlx::query!("INSERT INTO actor_lease (singleton, fence, clean_close) VALUES (1, 0, 1)")
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    Ok(())
}

/// Fails `FenceLost` unless `lease` still holds the row; `at` moves `last_commit_at`.
pub(crate) async fn check_fence(
    conn: &mut SqliteConnection,
    lease: &Lease,
    at: Option<Timestamp>,
) -> StoreResult<()> {
    let at = at.map(Timestamp::unix_millis);
    let fence = int(lease.fence().get(), "fence")?;
    let holder = lease.instance().as_bytes().to_vec();
    let changed = sqlx::query!(
        "UPDATE actor_lease SET last_commit_at = COALESCE(?1, last_commit_at)
         WHERE fence = ?2 AND holder = ?3",
        at,
        fence,
        holder,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    if changed == 1 {
        Ok(())
    } else {
        Err(fence_lost())
    }
}

impl SqliteSessionDb {
    pub(crate) async fn acquire_lease(
        &self,
        instance: ActorInstance,
        now: Timestamp,
    ) -> StoreResult<Lease> {
        let mut tx = self.begin_write().await?;
        let row = sqlx::query!("SELECT fence, clean_close FROM actor_lease")
            .fetch_optional(&mut *tx)
            .await
            .sql(ENTITY)?
            .ok_or_else(|| corrupt(ENTITY, "actor_lease"))?;
        let fence: u64 = int_from(row.fence, ENTITY, "fence")?;
        let fence = fence
            .checked_add(1)
            .ok_or_else(|| corrupt(ENTITY, "fence"))?;
        let prior_clean = flag_from(row.clean_close, ENTITY, "clean_close")?;
        let column = int(fence, "fence")?;
        let holder = instance.as_bytes().to_vec();
        let acquired_at = now.unix_millis();
        sqlx::query!(
            "UPDATE actor_lease SET fence = ?1, holder = ?2, acquired_at = ?3, clean_close = 0",
            column,
            holder,
            acquired_at,
        )
        .execute(&mut *tx)
        .await
        .sql(ENTITY)?;
        tx.commit().await.sql(ENTITY)?;
        Ok(Lease::new(instance, Fence::new(fence), prior_clean))
    }

    pub(crate) async fn close_lease(&self, lease: &Lease) -> StoreResult<()> {
        let mut tx = self.begin_write().await?;
        check_fence(&mut tx, lease, None).await?;
        sqlx::query!("UPDATE actor_lease SET clean_close = 1")
            .execute(&mut *tx)
            .await
            .sql(ENTITY)?;
        tx.commit().await.sql(ENTITY)?;
        // Closing the last connection checkpoints: no checked query can run `wal_checkpoint`,
        // whose columns have no declared type. A WAL left behind replays on the next open.
        self.close().await;
        Ok(())
    }
}
