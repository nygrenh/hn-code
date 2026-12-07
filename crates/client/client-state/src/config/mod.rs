//! Client-core settings.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::time::Duration;

use protocol::{DEFAULT_IDLE_MS, WireCodec};

use crate::view::ConflictPolicy;

/// Where unconfirmed changes live.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum OutboxDurability {
    /// In memory only; UIs get [`crate::view::ClientEvent::OutboxVolatile`].
    #[default]
    Volatile,
    /// Also written to the device store through [`crate::StoreWrite`] effects.
    Durable,
}

/// Whether the client writes catalog rows, feed cursors and session records to a cache.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum CacheMode {
    /// No cache writes.
    #[default]
    Off,
    /// [`crate::StoreWrite::Cache`] effects keep the cache current.
    On,
}

/// Bounds and deadlines of the client core (S3-2 §5.6, S3-1 §3.2).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClientConfig {
    /// `Hello.client.kind`, at most 16 bytes.
    pub client_kind: String,
    /// `Hello.client.name`, at most 64 bytes.
    pub client_name: String,
    /// `Hello.client.build`, at most 64 bytes.
    pub client_build: String,
    /// Codecs in preference order.
    pub codecs: Vec<WireCodec>,
    /// Requested idle timeout, in milliseconds.
    pub idle_ms: u32,
    /// Deadline of one request; a mutation then turns `Uncertain`, a read fails.
    pub request_deadline: Duration,
    /// Deadline of one blob chunk read.
    pub blob_deadline: Duration,
    /// Deadline for reaching the next phase while connecting.
    pub connect_deadline: Duration,
    /// Shortest reconnect delay.
    pub backoff_min: Duration,
    /// Longest reconnect delay.
    pub backoff_max: Duration,
    /// Unconfirmed changes per master; more are rejected locally.
    pub max_outbox: usize,
    /// Age at which an unconfirmed change is abandoned.
    pub outbox_max_age: Duration,
    /// What happens to a queue edit whose revision went stale.
    pub conflict_policy: ConflictPolicy,
    /// Where unconfirmed changes live.
    pub outbox: OutboxDurability,
    /// Whether the cache is written.
    pub cache: CacheMode,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            client_kind: String::from("hn-code"),
            client_name: String::from("hn-code"),
            client_build: String::new(),
            codecs: vec![WireCodec::Postcard, WireCodec::Json],
            idle_ms: DEFAULT_IDLE_MS,
            request_deadline: Duration::from_secs(30),
            blob_deadline: Duration::from_secs(60),
            connect_deadline: Duration::from_secs(10),
            backoff_min: Duration::from_millis(500),
            backoff_max: Duration::from_secs(30),
            max_outbox: 256,
            outbox_max_age: Duration::from_secs(24 * 60 * 60),
            conflict_policy: ConflictPolicy::Ask,
            outbox: OutboxDurability::Volatile,
            cache: CacheMode::Off,
        }
    }
}
