//! `messages` and `message_attachments`.
use crate::prelude::*;

use event_records::{AttachmentName, AttachmentRef};
use id_base::TurnId;
use session::{MessageOrigin, MessagePlace, MessageRecord};

use crate::{
    columns::{
        ContentColumns, JoinedBlob, blob, bytes_from, content_from, int_from, seq, seq_from,
        text_from,
    },
    error::corrupt,
};

const ENTITY: SessionEntity = SessionEntity::Message;

struct MessageRow {
    message_id: Vec<u8>,
    turn_id: Vec<u8>,
    item_id: Vec<u8>,
    origin: String,
    before_round: i64,
    content_inline: Option<String>,
    content_blob: Option<Vec<u8>>,
    content_preview: Option<String>,
    seq: i64,
    blob_size: Option<i64>,
    blob_media_type: Option<String>,
}

struct AttachmentRow {
    digest: Vec<u8>,
    name: String,
    size: Option<i64>,
    media_type: Option<String>,
}

impl TryFrom<AttachmentRow> for AttachmentRef {
    type Error = session::Error;

    fn try_from(row: AttachmentRow) -> StoreResult<Self> {
        let joined = JoinedBlob {
            digest: Some(row.digest),
            size: row.size,
            media_type: row.media_type,
        };
        Ok(Self {
            blob: joined
                .into_ref(ENTITY, "attachment")?
                .ok_or_else(|| corrupt(ENTITY, "attachment"))?,
            name: AttachmentName::new(row.name).stored(ENTITY, "attachment_name")?,
        })
    }
}

fn record_from(row: MessageRow, attachments: Vec<AttachmentRef>) -> StoreResult<MessageRecord> {
    let joined = JoinedBlob {
        digest: row.content_blob,
        size: row.blob_size,
        media_type: row.blob_media_type,
    };
    Ok(MessageRecord {
        message_id: bytes_from(&row.message_id, ENTITY, "message_id")?,
        turn_id: bytes_from(&row.turn_id, ENTITY, "turn_id")?,
        item_id: bytes_from(&row.item_id, ENTITY, "item_id")?,
        origin: text_from(&row.origin, ENTITY, "origin")?,
        before_round: int_from(row.before_round, ENTITY, "before_round")?,
        content: content_from(row.content_inline, joined, row.content_preview, ENTITY)?
            .ok_or_else(|| corrupt(ENTITY, "content"))?,
        attachments,
        seq: seq_from(row.seq, ENTITY, "seq")?,
    })
}

pub(super) async fn insert(
    conn: &mut SqliteConnection,
    message: &MessageRecord,
) -> StoreResult<()> {
    let id = blob(&message.message_id);
    let turn = blob(&message.turn_id);
    let item = blob(&message.item_id);
    let origin = message.origin.as_str();
    let before = i64::from(message.before_round);
    let content = ContentColumns::try_from(Some(&message.content))?;
    let seq_column = seq(message.seq)?;
    sqlx::query!(
        "INSERT INTO messages
           (message_id, turn_id, item_id, origin, before_round, content_inline, content_blob,
            content_preview, content_len, seq, content_media_type)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        id,
        turn,
        item,
        origin,
        before,
        content.inline,
        content.blob,
        content.preview,
        content.len,
        seq_column,
        content.media_type,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    for (ordinal, attachment) in message.attachments.iter().enumerate() {
        let ordinal = i64::try_from(ordinal).map_err(|_range| corrupt(ENTITY, "ordinal"))?;
        let digest = blob(&attachment.blob.digest);
        let name = attachment.name.as_str();
        let media_type = attachment.blob.media_type.as_str();
        sqlx::query!(
            "INSERT INTO message_attachments (message_id, ordinal, digest, name, media_type)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            id,
            ordinal,
            digest,
            name,
            media_type,
        )
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    }
    Ok(())
}

async fn read_attachments(
    conn: &mut SqliteConnection,
    message: &[u8],
) -> StoreResult<Vec<AttachmentRef>> {
    let rows = sqlx::query_as!(
        AttachmentRow,
        r#"SELECT a.digest, a.name, b.size AS "size?", a.media_type AS "media_type?"
           FROM message_attachments a LEFT JOIN blobs b ON b.digest = a.digest
           WHERE a.message_id = ?1 ORDER BY a.ordinal"#,
        message,
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    rows.into_iter().map(AttachmentRef::try_from).collect()
}

/// Reads a turn's messages by sequence, with their attachments.
pub(crate) async fn read_messages(
    conn: &mut SqliteConnection,
    turn: TurnId,
) -> StoreResult<Vec<MessageRecord>> {
    let id = blob(&turn);
    let rows = sqlx::query_as!(
        MessageRow,
        r#"SELECT m.message_id, m.turn_id, m.item_id, m.origin, m.before_round, m.content_inline,
                  m.content_blob, m.content_preview, m.seq,
                  b.size AS "blob_size?", m.content_media_type AS "blob_media_type?"
           FROM messages m LEFT JOIN blobs b ON b.digest = m.content_blob
           WHERE m.turn_id = ?1 ORDER BY m.seq"#,
        id,
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    let mut messages = Vec::with_capacity(rows.len());
    for row in rows {
        let attachments = read_attachments(conn, &row.message_id).await?;
        messages.push(record_from(row, attachments)?);
    }
    Ok(messages)
}

/// Reads one message with its attachments.
pub(super) async fn select_message(
    conn: &mut SqliteConnection,
    message: &[u8],
) -> StoreResult<Option<MessageRecord>> {
    let row = sqlx::query_as!(
        MessageRow,
        r#"SELECT m.message_id, m.turn_id, m.item_id, m.origin, m.before_round, m.content_inline,
                  m.content_blob, m.content_preview, m.seq,
                  b.size AS "blob_size?", m.content_media_type AS "blob_media_type?"
           FROM messages m LEFT JOIN blobs b ON b.digest = m.content_blob
           WHERE m.message_id = ?1"#,
        message,
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?;
    match row {
        None => Ok(None),
        Some(row) => {
            let attachments = read_attachments(conn, message).await?;
            record_from(row, attachments).map(Some)
        }
    }
}

/// Reads where every message stands, without its text.
pub(crate) async fn read_message_places(
    conn: &mut SqliteConnection,
) -> StoreResult<Vec<MessagePlace>> {
    let rows =
        sqlx::query!("SELECT message_id, turn_id, before_round, seq FROM messages ORDER BY seq")
            .fetch_all(&mut *conn)
            .await
            .sql(ENTITY)?;
    rows.into_iter()
        .map(|row| {
            Ok(MessagePlace {
                message_id: bytes_from(&row.message_id, ENTITY, "message_id")?,
                turn_id: bytes_from(&row.turn_id, ENTITY, "turn_id")?,
                before_round: int_from(row.before_round, ENTITY, "before_round")?,
                seq: seq_from(row.seq, ENTITY, "seq")?,
            })
        })
        .collect()
}

/// Reads a turn's user message.
pub(crate) async fn select_user_message(
    conn: &mut SqliteConnection,
    turn: TurnId,
) -> StoreResult<Option<MessageRecord>> {
    let messages = read_messages(conn, turn).await?;
    Ok(messages
        .into_iter()
        .find(|message| message.origin == MessageOrigin::User))
}
