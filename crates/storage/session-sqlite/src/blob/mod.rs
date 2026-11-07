//! The blob registry: `blobs` and `blob_refs`.
use crate::prelude::*;

use event_records::{BlobRef, MediaType};
use integrity_base::BlobDigest;
use session::{BlobHold, BlobHolder, BlobRegistration};

use crate::{
    SqliteSessionDb,
    columns::{blob, bytes_from, int, int_from, seq},
    error::corrupt,
};

const ENTITY: SessionEntity = SessionEntity::Blob;

/// Inserts a `blobs` row if absent; an existing row must describe the same content.
pub(crate) async fn register_blob(
    conn: &mut SqliteConnection,
    registration: &BlobRegistration,
) -> StoreResult<()> {
    let digest = blob(&registration.digest);
    let size = int(registration.size, "size")?;
    let media_type = registration.media_type.as_str();
    let at = registration.at.unix_millis();
    sqlx::query!(
        "INSERT INTO blobs (digest, size, media_type, created_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (digest) DO NOTHING",
        digest,
        size,
        media_type,
        at,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    let stored = sqlx::query!(
        "SELECT size, media_type FROM blobs WHERE digest = ?1",
        digest
    )
    .fetch_one(&mut *conn)
    .await
    .sql(ENTITY)?;
    if stored.size == size && stored.media_type == media_type {
        Ok(())
    } else {
        Err(corrupt(ENTITY, "registration"))
    }
}

/// Inserts a `blob_refs` row; a repeated hold is the same row.
pub(crate) async fn hold_blob(conn: &mut SqliteConnection, hold: &BlobHold) -> StoreResult<()> {
    let digest = blob(&hold.digest);
    let (event, item) = match hold.holder {
        BlobHolder::Event(event) => (Some(seq(event)?), None),
        BlobHolder::Item(item) => (None, Some(blob(&item))),
    };
    sqlx::query!(
        "INSERT INTO blob_refs (digest, holder_event_seq, holder_item_id) VALUES (?1, ?2, ?3)
         ON CONFLICT DO NOTHING",
        digest,
        event,
        item,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

/// Deletes an item-held `blob_refs` row. Event-held refs are permanent.
pub(crate) async fn release_blob(conn: &mut SqliteConnection, hold: &BlobHold) -> StoreResult<()> {
    let BlobHolder::Item(item) = hold.holder else {
        return Err(corrupt(ENTITY, "release"));
    };
    let digest = blob(&hold.digest);
    let item = blob(&item);
    sqlx::query!(
        "DELETE FROM blob_refs WHERE digest = ?1 AND holder_item_id = ?2",
        digest,
        item,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

impl SqliteSessionDb {
    pub(crate) async fn read_blob_authorised(&self, digest: BlobDigest) -> StoreResult<bool> {
        let mut tx = self.begin_read().await?;
        let digest = blob(&digest);
        let found = sqlx::query_scalar!(
            "SELECT EXISTS (SELECT 1 FROM blob_refs WHERE digest = ?1)",
            digest,
        )
        .fetch_one(&mut *tx)
        .await
        .sql(ENTITY)?;
        Ok(found != 0)
    }

    pub(crate) async fn read_blob(&self, digest: BlobDigest) -> StoreResult<Option<BlobRef>> {
        let mut tx = self.begin_read().await?;
        let column = blob(&digest);
        let row = sqlx::query!(
            "SELECT digest, size, media_type FROM blobs WHERE digest = ?1",
            column
        )
        .fetch_optional(&mut *tx)
        .await
        .sql(ENTITY)?;
        row.map(|row| {
            Ok(BlobRef {
                digest: bytes_from(&row.digest, ENTITY, "digest")?,
                size: int_from(row.size, ENTITY, "size")?,
                media_type: MediaType::new(row.media_type).stored(ENTITY, "media_type")?,
            })
        })
        .transpose()
    }
}
