use crate::prelude::*;

use event_records::{ArgsContent, BoundedText, EventSeq, ToolOrigin, ToolSubject};
use id_base::{ToolCallId, TurnId};
use session::{ChildCursor, ChildPage, OpenChildren, ScriptCursor, ScriptPage, ToolCallRecord};

use crate::{
    SqliteSessionDb,
    columns::{blob, int_from, seq},
    error::{corrupt, invalid, not_found},
    meta::select_meta,
    state::read_summary,
};

use super::read::{next_child, next_open_child, next_script};

const ENTITY: SessionEntity = SessionEntity::ToolCall;
const MAX_PAGE_BYTES: u32 = 60 * 1024;

/// Wire bytes of a row besides its texts: ids, numbers, blob references and the digest.
const FIXED_ROW_BYTES: usize = 4096;

/// Wire bytes of a subject's omitted count, with its key.
const OMITTED_BYTES: usize = 40;
/// Argument bytes a page carries; the rest is read through the call.
const ARGS_PREVIEW_BYTES: usize = 2048;

fn json_char_bytes(character: char) -> usize {
    match character {
        '"' | '\\' => 2,
        '\0'..='\u{1f}' => 6,
        _ => character.len_utf8(),
    }
}

fn json_text_bytes(text: &str) -> usize {
    text.chars().map(json_char_bytes).sum()
}

fn json_list_bytes<'a>(texts: impl Iterator<Item = &'a str>) -> usize {
    // Two quotes and a comma per text.
    texts.map(|text| json_text_bytes(text) + 3).sum()
}

/// An upper bound of the row's encoded size on the wire, without its summary.
/// The output preview is not sent, and inline arguments are sent as a preview.
fn row_bytes(row: &ToolCallRecord) -> usize {
    let args = match &row.args {
        ArgsContent::Inline(text) => BoundedText::<ARGS_PREVIEW_BYTES>::truncated(text.as_str()),
        ArgsContent::Blob { preview, .. } => preview.clone(),
    };
    let origin = match &row.origin {
        ToolOrigin::Model {
            provider_call_id, ..
        } => json_text_bytes(provider_call_id.as_str()),
        ToolOrigin::Script { .. } => 0,
    };
    let subject = match &row.subject {
        ToolSubject::Refusal => 0,
        ToolSubject::Delegated { short_description } => {
            OMITTED_BYTES + json_text_bytes(short_description.as_str())
        }
        ToolSubject::Paths { paths, .. } => {
            OMITTED_BYTES + json_list_bytes(paths.iter().map(BoundedText::as_str))
        }
        ToolSubject::Argv { words, .. } => {
            OMITTED_BYTES + json_list_bytes(words.iter().map(BoundedText::as_str))
        }
        ToolSubject::OpaqueCommand { text, .. } => OMITTED_BYTES + json_text_bytes(text.as_str()),
        ToolSubject::Other(text) => json_text_bytes(text.as_str()),
    };
    let inline = row
        .capture
        .as_ref()
        .and_then(|capture| capture.inline.as_ref())
        .map_or(0, |text| json_text_bytes(text.as_str()));
    let names = row.child_digest.as_ref().map_or(0, |digest| {
        json_list_bytes(
            digest
                .unreleased_first_names
                .iter()
                .map(BoundedText::as_str),
        )
    });
    FIXED_ROW_BYTES
        + json_text_bytes(args.as_str())
        + json_text_bytes(row.tool_name.as_str())
        + origin
        + subject
        + inline
        + names
}

/// Collects whole rows while they fit.
struct Page {
    remaining: usize,
    rows: Vec<ToolCallRecord>,
}

impl Page {
    fn new(byte_limit: u32) -> Self {
        Self {
            remaining: byte_limit.min(MAX_PAGE_BYTES) as usize,
            rows: Vec::new(),
        }
    }

    /// Adds `row` when it fits; the first row must. A summary that would push its row
    /// past the largest page is cut, so every row can be read.
    fn push(&mut self, mut row: ToolCallRecord) -> StoreResult<bool> {
        let mut bytes = row_bytes(&row);
        if let Some(summary) = row.summary.as_mut() {
            let room = (MAX_PAGE_BYTES as usize).saturating_sub(bytes);
            let mut used = 0;
            let fitting: String = summary
                .as_str()
                .chars()
                .take_while(|character| {
                    used += json_char_bytes(*character);
                    used <= room
                })
                .collect();
            if fitting.len() < summary.as_str().len() {
                *summary = BoundedText::truncated(&fitting);
            }
            bytes += json_text_bytes(summary.as_str());
        }
        if bytes > self.remaining {
            if self.rows.is_empty() {
                return Err(invalid("byte_limit"));
            }
            return Ok(false);
        }
        self.remaining -= bytes;
        self.rows.push(row);
        Ok(true)
    }
}

impl SqliteSessionDb {
    pub(crate) async fn children_page(
        &self,
        parent: ToolCallId,
        cursor: Option<ChildCursor>,
        byte_limit: u32,
    ) -> StoreResult<ChildPage> {
        let mut tx = self.begin_read().await?;
        let meta = select_meta(&mut tx).await?;
        let head = read_summary(&mut tx, meta.session_id).await?.head;
        let parent_key = blob(&parent);
        let exists = sqlx::query_scalar!("SELECT EXISTS(SELECT 1 FROM tool_calls WHERE tool_call_id = ?1 AND origin = 'model' AND tool_name = 'run_script')", parent_key)
            .fetch_one(&mut *tx).await.sql(ENTITY)?;
        if exists == 0 {
            return Err(not_found(ENTITY));
        }
        let count = sqlx::query_scalar!("SELECT COALESCE(max(ordinal) + 1, 0) AS \"count!: i64\" FROM tool_calls WHERE parent_tool_call_id = ?1 AND origin = 'script'", parent_key)
            .fetch_one(&mut *tx).await.sql(ENTITY)?;
        let count: u32 = int_from(count, ENTITY, "child_count")?;
        let (high_water, mut next_ordinal) = match cursor {
            None => (count, 0),
            Some(cursor)
                if cursor.session_id == meta.session_id
                    && cursor.parent == parent
                    && cursor.high_water <= count
                    && cursor.next_ordinal < cursor.high_water =>
            {
                (cursor.high_water, cursor.next_ordinal)
            }
            Some(_) => return Err(invalid("cursor")),
        };
        let mut page = Page::new(byte_limit);
        while next_ordinal < high_water {
            let row = next_child(
                &mut tx,
                &parent_key,
                i64::from(next_ordinal),
                i64::from(high_water),
            )
            .await?
            .ok_or_else(|| corrupt(ENTITY, "child_ordinal"))?;
            if row.origin.ordinal() != next_ordinal {
                return Err(corrupt(ENTITY, "child_ordinal"));
            }
            if !page.push(row)? {
                break;
            }
            next_ordinal = next_ordinal
                .checked_add(1)
                .ok_or_else(|| invalid("ordinal"))?;
        }
        let next = (next_ordinal < high_water).then_some(ChildCursor {
            session_id: meta.session_id,
            parent,
            high_water,
            next_ordinal,
        });
        Ok(ChildPage {
            head,
            total: high_water,
            rows: page.rows,
            next,
        })
    }

    pub(crate) async fn open_children(
        &self,
        parent: ToolCallId,
        byte_limit: u32,
    ) -> StoreResult<OpenChildren> {
        let mut tx = self.begin_read().await?;
        let meta = select_meta(&mut tx).await?;
        let head = read_summary(&mut tx, meta.session_id).await?.head;
        let parent_key = blob(&parent);
        let turn_key = sqlx::query_scalar!("SELECT turn_id FROM tool_calls WHERE tool_call_id = ?1 AND origin = 'model' AND tool_name = 'run_script'", parent_key)
            .fetch_optional(&mut *tx).await.sql(ENTITY)?
            .ok_or_else(|| not_found(ENTITY))?;
        let total = sqlx::query_scalar!("SELECT count(*) FROM tool_calls WHERE turn_id = ?1 AND parent_tool_call_id = ?2 AND state <> 'completed'", turn_key, parent_key)
            .fetch_one(&mut *tx).await.sql(ENTITY)?;
        let mut page = Page::new(byte_limit);
        let mut from = 0;
        while let Some(row) = next_open_child(&mut tx, &turn_key, &parent_key, from).await? {
            from = i64::from(row.origin.ordinal()) + 1;
            if !page.push(row)? {
                break;
            }
        }
        Ok(OpenChildren {
            head,
            total: int_from(total, ENTITY, "open_child_count")?,
            rows: page.rows,
        })
    }

    pub(crate) async fn scripts_page(
        &self,
        turn: TurnId,
        cursor: Option<ScriptCursor>,
        byte_limit: u32,
    ) -> StoreResult<ScriptPage> {
        let mut tx = self.begin_read().await?;
        let meta = select_meta(&mut tx).await?;
        let head = read_summary(&mut tx, meta.session_id).await?.head;
        let turn_key = blob(&turn);
        let exists = sqlx::query_scalar!(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE turn_id = ?1)",
            turn_key
        )
        .fetch_one(&mut *tx)
        .await
        .sql(ENTITY)?;
        if exists == 0 {
            return Err(not_found(SessionEntity::Turn));
        }
        let (high_water, mut after): (EventSeq, Option<EventSeq>) = match cursor {
            None => (head.seq(), None),
            Some(cursor)
                if cursor.session_id == meta.session_id
                    && cursor.turn == turn
                    && cursor.high_water <= head.seq()
                    && cursor.after.is_some_and(|after| after < cursor.high_water) =>
            {
                (cursor.high_water, cursor.after)
            }
            Some(_) => return Err(invalid("cursor")),
        };
        let high = seq(high_water)?;
        if let Some(after) = after {
            let after = seq(after)?;
            let valid = sqlx::query_scalar!("SELECT EXISTS(SELECT 1 FROM tool_calls WHERE turn_id = ?1 AND origin = 'model' AND tool_name = 'run_script' AND requested_seq = ?2)", turn_key, after)
                .fetch_one(&mut *tx).await.sql(ENTITY)?;
            if valid == 0 {
                return Err(invalid("cursor"));
            }
        }
        let total = sqlx::query_scalar!("SELECT count(*) FROM tool_calls WHERE turn_id = ?1 AND origin = 'model' AND tool_name = 'run_script' AND requested_seq <= ?2", turn_key, high)
            .fetch_one(&mut *tx).await.sql(ENTITY)?;
        let mut page = Page::new(byte_limit);
        let mut more = false;
        while let Some(row) = next_script(
            &mut tx,
            &turn_key,
            after.map(seq).transpose()?.unwrap_or(0),
            high,
        )
        .await?
        {
            let requested = row.requested_seq;
            if !page.push(row)? {
                more = true;
                break;
            }
            after = Some(requested);
        }
        let next = more.then_some(ScriptCursor {
            session_id: meta.session_id,
            turn,
            high_water,
            after,
        });
        Ok(ScriptPage {
            head,
            total: int_from(total, ENTITY, "script_count")?,
            rows: page.rows,
            next,
        })
    }
}
