//! The `SubscribeQueue` pump: a snapshot or the changes since the cursor, `Live`, then
//! live changes (S3-2 §3.7, S3-3 §3.3).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use observe_base::tracing::debug;
use protocol::{
    Corr, EndReason, Kind, MAX_BODY, MAX_PUSH_ENTRIES, Page, QueueChange, QueueChangeEntry,
    QueueChanges, QueueCursor, QueueSnapshotPage, ResetReason, ServerBody, SubHead, SubId,
    SubscribeQueue, WorkItemSummary,
};
use session_runtime::QueueFeedItem;

use super::{durable, end, live, opened, release, reset, runtime_refused};
use crate::{
    conn::{Conn, outbound::SubKey},
    wire::{errors::local, inbound, outbound},
};

/// The encoded size one snapshot or change frame aims for.
const FRAME_BUDGET: usize = MAX_BODY / 2;

/// Registers a queue sub, answers `Subscribed`, then pumps until the sub ends.
pub(crate) async fn queue(conn: Arc<Conn>, corr: Corr, sub: SubId, body: SubscribeQueue) {
    let (session_id, request) = inbound::queue::subscribe_queue(&body);
    let deadline = conn.shared.config.parts().request_deadline;
    let started = tokio::time::timeout(
        deadline,
        conn.shared.runtime.subscribe_queue(session_id, request),
    )
    .await;
    let mut feed = match started {
        Ok(Ok(feed)) => feed,
        Ok(Err(error)) => {
            return runtime_refused(&conn, corr, sub, &error, Kind::SUBSCRIBE_QUEUE);
        }
        Err(_elapsed) => {
            return super::refused(
                &conn,
                corr,
                sub,
                local(
                    &protocol::ErrorDetail::Timeout {
                        op: protocol::TimeoutOp::REQUEST,
                    },
                    "request timed out",
                    None,
                ),
            );
        }
    };
    let head = SubHead::Queue {
        head_change_seq: feed.head_change_seq(),
    };
    let Some(key) = opened(&conn, corr, sub, request.from.unwrap_or(0), head) else {
        return;
    };
    let mut replay = true;
    loop {
        if replay {
            conn.out.room(key).await;
        }
        let item = tokio::select! {
            item = feed.next() => item,
            () = conn.out.closed().cancelled() => break,
        };
        let continued = match item {
            Ok(Some(QueueFeedItem::Snapshot { change_seq, items })) => snapshot(
                &conn,
                key,
                change_seq,
                items.iter().map(outbound::work_item),
            ),
            Ok(Some(QueueFeedItem::Changes(changes))) => changes_frames(
                &conn,
                key,
                changes.iter().map(|change| QueueChangeEntry {
                    change_seq: change.change_seq,
                    change: QueueChange::Upsert(outbound::work_item(&change.item)),
                }),
            ),
            Ok(Some(QueueFeedItem::Live { change_seq })) => {
                replay = false;
                live(&conn, key, change_seq.saturating_add(1))
            }
            Ok(Some(QueueFeedItem::Reset {
                reason,
                resume_from,
            })) => {
                let reason = match reason {
                    session_runtime::ResetReason::Lagged => ResetReason::LAGGED,
                    session_runtime::ResetReason::SourceRestarted => ResetReason::SOURCE_RESTARTED,
                };
                reset(&conn, key, reason, resume_from);
                false
            }
            Ok(Some(QueueFeedItem::Ended { .. }) | None) => {
                end(&conn, key, EndReason::SHUTDOWN);
                false
            }
            Err(error) => {
                debug!(error = %error, "queue feed failed");
                reset(
                    &conn,
                    key,
                    ResetReason::SOURCE_RESTARTED,
                    conn.out.sent_through(key).saturating_add(1),
                );
                false
            }
        };
        if !continued {
            break;
        }
    }
    release(&conn, key);
}

fn item_cost(item: &WorkItemSummary) -> usize {
    item.preview.len().saturating_mul(2).saturating_add(512)
}

/// Sends the rows as snapshot pages; the last carries `change_seq`.
fn snapshot(
    conn: &Conn,
    key: SubKey,
    change_seq: u64,
    items: impl Iterator<Item = WorkItemSummary>,
) -> bool {
    let send = |page: Page, items: Vec<WorkItemSummary>| {
        let body = ServerBody::QueueSnapshotPage(QueueSnapshotPage {
            page,
            items,
            cursor: QueueCursor { change_seq },
        });
        durable(conn, key, body, Some(change_seq))
    };
    let mut batch = Vec::new();
    let mut size = 0_usize;
    for item in items {
        let cost = item_cost(&item);
        if !batch.is_empty()
            && (size.saturating_add(cost) > FRAME_BUDGET || batch.len() >= MAX_PUSH_ENTRIES)
        {
            if !send(Page::More, std::mem::take(&mut batch)) {
                return false;
            }
            size = 0;
        }
        size = size.saturating_add(cost);
        batch.push(item);
    }
    send(Page::Last, batch)
}

/// Sends changes in frames of at least one entry each.
fn changes_frames(
    conn: &Conn,
    key: SubKey,
    changes: impl Iterator<Item = QueueChangeEntry>,
) -> bool {
    let send = |changes: Vec<QueueChangeEntry>| {
        let through = changes.last().map(|change| change.change_seq);
        durable(
            conn,
            key,
            ServerBody::QueueChanges(QueueChanges { changes }),
            through,
        )
    };
    let mut batch = Vec::new();
    let mut size = 0_usize;
    for change in changes {
        let cost = match &change.change {
            QueueChange::Upsert(item) => item_cost(item),
            QueueChange::Removed(_) => 64,
        };
        if !batch.is_empty()
            && (size.saturating_add(cost) > FRAME_BUDGET || batch.len() >= MAX_PUSH_ENTRIES)
        {
            if !send(std::mem::take(&mut batch)) {
                return false;
            }
            size = 0;
        }
        size = size.saturating_add(cost);
        batch.push(change);
    }
    batch.is_empty() || send(batch)
}
