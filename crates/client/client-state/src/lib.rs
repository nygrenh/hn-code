//! Sans-I/O client core: one state machine from inputs to effects (S3-1 §3.2).
//!
//! [`ClientState::handle`] takes the current time and one [`Input`] and returns
//! [`Effect`]s; the async runtime performs them and feeds results back. The crate
//! owns correlation, the outbox, Hello/Welcome, subscriptions and cursors, chain
//! verification with `hn-code-event-log`, and the projections. It holds no socket,
//! task, timer, codec or key material.
//!
//! The [`view`] module is the only part user interfaces build on; it names no
//! protocol DTO. Wire-to-view conversion is private to this crate.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    client_state_err {
        Invalid { field: &'static str },
        Entropy,
        Port { name: &'static str },
        PortConflict { name: &'static str }
    }
);

pub use config::{CacheMode, ClientConfig, OutboxDurability};
pub use machine::{ClientState, ConnectionId, Effect, Input, OutboundFrame, TransportEvent};
pub use ports::{
    CacheWrite, CachedCursor, CachedMaster, CachedRecord, CatalogKey, CatalogRow, ClientCache,
    ClientRegistry, Clock, CredentialStore, CursorScope, DeviceCredential, Entropy,
    MAX_CATALOG_ROW_BYTES, MAX_OUTBOX_PAYLOAD_BYTES, MasterState, OUTBOX_HEARTBEAT_INTERVAL,
    OUTBOX_OWNER_STALE_AFTER, OsEntropy, OutboxStore, OwnerInstance, RegistryRecord, StoredIntent,
    SystemClock,
};
pub use store::{ClaimedIntent, StoreWrite};

mod attention;
mod catalog;
mod config;
mod correlation;
mod error;
mod machine;
mod master;
mod outbox;
mod ports;
mod queue;
mod session;
mod store;
mod subscriptions;
mod wire;

pub mod prelude;
pub mod re_exports;
pub mod view;
