//! An item's attempts and retries, for `GetWorkItem`.
use crate::prelude::*;

use id_base::ItemId;
use work_queue::{AttemptSummary, ItemHistory};

use crate::{
    SqliteSessionDb,
    columns::{blob, bytes_from, int_from, optional_time_from, time_from},
};

impl SqliteSessionDb {
    pub(crate) async fn read_item_history(
        &self,
        item: ItemId,
        limit: u16,
    ) -> StoreResult<ItemHistory> {
        const ATTEMPT: SessionEntity = SessionEntity::Attempt;
        const ITEM: SessionEntity = SessionEntity::WorkItem;
        let mut tx = self.begin_read().await?;
        let id = blob(&item);
        let count = i64::from(limit);
        let attempts = sqlx::query!(
            r#"SELECT number AS "number!: i64", started_at, finished_at FROM (
                 SELECT ROW_NUMBER() OVER (ORDER BY started_at, rowid) AS number,
                        started_at, finished_at
                 FROM execution_attempts WHERE item_id = ?1)
               ORDER BY number DESC LIMIT ?2"#,
            id,
            count,
        )
        .fetch_all(&mut *tx)
        .await
        .sql(ATTEMPT)?
        .into_iter()
        .rev()
        .map(|row| {
            Ok(AttemptSummary {
                number: int_from(row.number, ATTEMPT, "number")?,
                started_at: time_from(row.started_at, ATTEMPT, "started_at")?,
                finished_at: optional_time_from(row.finished_at, ATTEMPT, "finished_at")?,
            })
        })
        .collect::<StoreResult<Vec<_>>>()?;
        let linked = sqlx::query_scalar!(
            "SELECT item_id FROM work_items WHERE retry_of = ?1
             ORDER BY submitted_at DESC, rowid DESC LIMIT ?2",
            id,
            count,
        )
        .fetch_all(&mut *tx)
        .await
        .sql(ITEM)?
        .into_iter()
        .rev()
        .map(|linked| bytes_from(&linked, ITEM, "item_id"))
        .collect::<StoreResult<Vec<ItemId>>>()?;
        Ok(ItemHistory { attempts, linked })
    }
}
