//! Subscriptions (0x06xx, S3-2 §3.7). The sub id is in the frame header.
use crate::prelude::*;

use id_base::{ProjectId, SessionId};
use serde::{Deserialize, Serialize};

use crate::header::SubId;
use crate::msg::queue::MAX_INCLUDE_TERMINAL;
use crate::types::{Archived, DeltaMode, Follow, SessionStatus, WireEventHash};
use crate::validate::range;

/// Session-list feed cursor (master `change_seq`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeedCursor {
    /// Last seen feed sequence.
    pub seq: u64,
}

/// Session event cursor: replay `(after_seq, head]`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventCursor {
    /// Last seen sequence; 0 = from the start.
    pub after_seq: u64,
    /// Hash of that event, checked by the server.
    pub after_hash: Option<WireEventHash>,
}

/// Queue feed cursor.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueCursor {
    /// Last seen queue change sequence.
    pub change_seq: u64,
}

/// Attention feed cursor (master `attention_seq`, no epoch; S4 R-08).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttentionCursor {
    /// Last seen attention sequence.
    pub seq: u64,
}

/// Subscribes to the master catalog feed (0x0601).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubscribeSessionList {
    /// Resume cursor; `None` = snapshot.
    pub from: Option<FeedCursor>,
    /// Restrict to one project.
    pub project_id: Option<ProjectId>,
    /// Whether archived sessions are included.
    pub include_archived: Archived,
}

/// Subscribes to one session's events (0x0602).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubscribeSession {
    /// The session.
    pub session_id: SessionId,
    /// Resume cursor.
    pub from: EventCursor,
    /// Which deltas to receive.
    pub deltas: DeltaMode,
    /// Whether to stay live after replay.
    pub follow: Follow,
}

/// Subscribes to one session's queue feed (0x0603).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubscribeQueue {
    /// The session.
    pub session_id: SessionId,
    /// Resume cursor; `None` = snapshot.
    pub from: Option<QueueCursor>,
    /// Recent terminal items in snapshots, 0..64.
    pub include_terminal: u16,
}

impl Validate for SubscribeQueue {
    fn validate(&self) -> Result<(), Error> {
        range(
            "include_terminal",
            self.include_terminal,
            0,
            MAX_INCLUDE_TERMINAL,
        )
    }
}

/// Subscribes to the master attention feed (0x0604).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubscribeAttention {
    /// Resume cursor; `None` = snapshot.
    pub from: Option<AttentionCursor>,
}

/// The head of a target at registration. Variant order is append-only.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum SubHead {
    /// Session subscription.
    Session {
        /// Head sequence.
        head_seq: u64,
        /// Head hash; `None` for an empty log.
        head_hash: Option<WireEventHash>,
        /// Current status.
        status: SessionStatus,
    },
    /// Session-list feed.
    Feed {
        /// Head feed sequence.
        head_seq: u64,
    },
    /// Queue feed.
    Queue {
        /// Head change sequence.
        head_change_seq: u64,
    },
    /// Attention feed.
    Attention {
        /// Head attention sequence.
        head_seq: u64,
    },
}

/// Registration succeeded; sent before any replay frame (0x0610).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subscribed {
    /// Target head.
    pub head: SubHead,
}

/// Ends a subscription (0x0611).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unsubscribe {
    /// The subscription.
    pub target_sub: SubId,
}

/// After this, no frame with that sub is sent (0x0612).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unsubscribed {
    /// The subscription.
    pub target_sub: SubId,
}

no_bounds!(
    FeedCursor,
    EventCursor,
    QueueCursor,
    AttentionCursor,
    SubscribeSessionList,
    SubscribeSession,
    SubscribeAttention,
    SubHead,
    Subscribed,
    Unsubscribe,
    Unsubscribed,
);

wire_body! {
    SubscribeSessionList => SUBSCRIBE_SESSION_LIST,
    SubscribeSession => SUBSCRIBE_SESSION,
    SubscribeQueue => SUBSCRIBE_QUEUE,
    SubscribeAttention => SUBSCRIBE_ATTENTION,
    Subscribed => SUBSCRIBED,
    Unsubscribe => UNSUBSCRIBE,
    Unsubscribed => UNSUBSCRIBED,
}
