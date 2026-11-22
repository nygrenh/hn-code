//! Subscription pumps: `SubscribeSession`, `SubscribeSessionList`, `SubscribeQueue` and
//! `SubscribeAttention` (S3-2 §3.7-§3.8, §5.2-§5.4).
//!
//! A pump registers with the runtime, answers `Subscribed`, then pushes into the sub's
//! outbound queue. Replay is pull-paced; live durable overflow resets the sub.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use protocol::{
    Corr, EndReason, Live, ResetReason, ServerBody, SubHead, SubId, SubscriptionEnded,
    SubscriptionReset, WireError,
};

use crate::{
    conn::{
        Conn,
        outbound::{Pushed, SubKey},
    },
    wire::errors::wire_error,
};

pub(crate) use attention::attention;
pub(crate) use queue::queue;
pub(crate) use session::session;
pub(crate) use session_list::session_list;

mod attention;
mod blocks;
mod queue;
mod session;
mod session_list;

/// Answers the request after the queue opened; `None` when the sub was dropped meanwhile.
fn opened(conn: &Conn, corr: Corr, sub: SubId, sent: u64, head: SubHead) -> Option<SubKey> {
    let key = conn.out.open(sub, sent);
    let attached = match conn.subs().get_mut(&sub) {
        Some(entry) if entry.key.is_none() => {
            entry.key = Some(key);
            true
        }
        _ => false,
    };
    if !attached {
        conn.out.remove(key);
        return None;
    }
    conn.complete(
        corr,
        Ok(ServerBody::Subscribed(protocol::Subscribed { head })),
    );
    Some(key)
}

/// Fails the request and frees the reserved sub id.
fn refused(conn: &Conn, corr: Corr, sub: SubId, error: WireError) {
    conn.subs().remove(&sub);
    conn.complete(corr, Err(error));
}

fn runtime_refused(
    conn: &Conn,
    corr: Corr,
    sub: SubId,
    error: &master_runtime::Error,
    kind: protocol::Kind,
) {
    refused(
        conn,
        corr,
        sub,
        wire_error(error, kind, None, conn.shared.capacities),
    );
}

/// Frees the sub id once the pump ends, unless it was replaced.
fn release(conn: &Conn, key: SubKey) {
    let mut subs = conn.subs();
    if subs
        .get(&key.sub)
        .is_some_and(|entry| entry.key == Some(key))
    {
        subs.remove(&key.sub);
    }
}

fn reset(conn: &Conn, key: SubKey, reason: ResetReason, resume_from: u64) {
    let body = ServerBody::SubscriptionReset(SubscriptionReset {
        reason,
        resume_from,
    });
    if let Ok(frame) = conn.frame(Corr(0), key.sub, body) {
        conn.out.reset(key, frame);
    }
}

fn end(conn: &Conn, key: SubKey, reason: EndReason) {
    let body = ServerBody::SubscriptionEnded(SubscriptionEnded { reason });
    if let Ok(frame) = conn.frame(Corr(0), key.sub, body) {
        conn.out.end(key, frame);
    }
}

/// Pushes a durable frame; on overflow resets the sub and returns `false`.
fn durable(conn: &Conn, key: SubKey, body: ServerBody, through: Option<u64>) -> bool {
    let Ok(frame) = conn.frame(Corr(0), key.sub, body) else {
        reset(
            conn,
            key,
            ResetReason::RESYNC_REQUIRED,
            conn.out.sent_through(key).saturating_add(1),
        );
        return false;
    };
    match conn.out.push_durable(key, frame, through) {
        Pushed::Queued | Pushed::Dropped => true,
        Pushed::Closed => false,
        Pushed::Overflow => {
            reset(
                conn,
                key,
                ResetReason::LAGGED,
                conn.out.sent_through(key).saturating_add(1),
            );
            false
        }
    }
}

fn live(conn: &Conn, key: SubKey, next: u64) -> bool {
    durable(conn, key, ServerBody::Live(Live { next }), None)
}
