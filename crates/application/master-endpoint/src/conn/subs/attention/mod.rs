//! The `SubscribeAttention` pump: a snapshot or the transitions after the cursor, `Live`,
//! then transitions after each catalog commit (S3-2 §3.8, S4 R-08).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use catalog::{FeedCursor, FeedRead, FeedResume, PageLimit};
use observe_base::tracing::debug;
use protocol::{
    AttentionChanges, AttentionCursor, AttentionEntryW, AttentionSnapshotPage, Corr, Kind, Page,
    ResetReason, ServerBody, SubHead, SubId, SubscribeAttention,
};

use super::{durable, live, opened, release, reset, runtime_refused};
use crate::{
    conn::{Conn, outbound::SubKey},
    wire::outbound,
};

/// Rows read per catalog call, at most one frame's worth of entries.
const READ_LIMIT: u16 = 64;

/// Registers an attention sub, answers `Subscribed`, then pumps until it ends.
pub(crate) async fn attention(conn: Arc<Conn>, corr: Corr, sub: SubId, body: SubscribeAttention) {
    let runtime = &conn.shared.runtime;
    let Ok(limit) = PageLimit::try_from(READ_LIMIT) else {
        return super::refused(
            &conn,
            corr,
            sub,
            crate::wire::errors::internal("page limit rejected"),
        );
    };
    let mut watch = runtime.feed_watch();
    let position = match runtime.feed_position().await {
        Ok(position) => position,
        Err(error) => {
            return runtime_refused(&conn, corr, sub, &error, Kind::SUBSCRIBE_ATTENTION);
        }
    };
    let resume_from = body
        .from
        .and_then(|from| FeedCursor::try_from(from.seq).ok())
        .filter(|cursor| position.resume(*cursor) == FeedResume::Changes);
    let head = SubHead::Attention {
        head_seq: position.head().to_u64(),
    };
    let sent = resume_from.map_or(0, FeedCursor::to_u64);
    let Some(key) = opened(&conn, corr, sub, sent, head) else {
        return;
    };
    let mut cursor = match resume_from {
        Some(cursor) => cursor,
        None => {
            if !snapshot(&conn, key, position.head(), limit).await {
                return release(&conn, key);
            }
            position.head()
        }
    };
    let mut live_sent = false;
    loop {
        conn.out.room(key).await;
        let page = match runtime.attention_since(cursor, limit).await {
            Ok(FeedRead::Changes(page)) => page,
            Ok(FeedRead::SnapshotRequired) => {
                reset(
                    &conn,
                    key,
                    ResetReason::RESYNC_REQUIRED,
                    cursor.to_u64().saturating_add(1),
                );
                break;
            }
            Err(error) => {
                debug!(error = %error, "attention feed not read");
                reset(
                    &conn,
                    key,
                    ResetReason::SOURCE_RESTARTED,
                    cursor.to_u64().saturating_add(1),
                );
                break;
            }
        };
        let entries: Vec<AttentionEntryW> = page
            .items
            .iter()
            .filter_map(outbound::attention_entry)
            .collect();
        if !entries.is_empty() {
            let through = entries.last().map(|entry| entry.seq);
            let body = ServerBody::AttentionChanges(AttentionChanges { entries });
            if !durable(&conn, key, body, through) {
                break;
            }
        }
        cursor = page.next;
        if page.more {
            continue;
        }
        if !live_sent {
            if !live(&conn, key, cursor.to_u64().saturating_add(1)) {
                break;
            }
            live_sent = true;
        }
        tokio::select! {
            changed = watch.changed() => {
                if changed.is_err() {
                    super::end(&conn, key, protocol::EndReason::SHUTDOWN);
                    break;
                }
            }
            () = conn.out.closed().cancelled() => break,
        }
    }
    release(&conn, key);
}

/// Sends every session with attention as snapshot pages; the last carries `cursor`.
async fn snapshot(conn: &Conn, key: SubKey, cursor: FeedCursor, limit: PageLimit) -> bool {
    let runtime = &conn.shared.runtime;
    let mut after = None;
    loop {
        conn.out.room(key).await;
        let page = match runtime.list_attention(after, limit).await {
            Ok(page) => page,
            Err(error) => {
                debug!(error = %error, "attention not listed for a snapshot");
                reset(conn, key, ResetReason::SOURCE_RESTARTED, 0);
                return false;
            }
        };
        let last = page.next.is_none();
        let body = ServerBody::AttentionSnapshotPage(AttentionSnapshotPage {
            page: if last { Page::Last } else { Page::More },
            entries: page
                .items
                .iter()
                .filter_map(outbound::attention_entry)
                .collect(),
            cursor: AttentionCursor {
                seq: cursor.to_u64(),
            },
        });
        if !durable(conn, key, body, last.then_some(cursor.to_u64())) {
            return false;
        }
        match page.next {
            Some(next) => after = Some(next),
            None => return true,
        }
    }
}
