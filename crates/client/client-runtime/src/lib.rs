//! Async client runtime: drives `hn-code-client-state` over transport and secure channel.
//!
//! [`ClientRuntime::start`] spawns one state-owner task that holds the
//! [`client_state::ClientState`] and performs its effects, plus one connection
//! task per live master connection. UIs talk to it through a cloneable
//! [`ClientHandle`]: intents in, [`RuntimeEvent`]s out through a bounded
//! [`EventStream`], and immutable [`ClientSnapshot`]s for reading views.
//!
//! Pinging, liveness, reconnect backoff and request deadlines live in
//! client-state; this crate keeps one timer for the latest wake it asked for.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    client_runtime_err {
        Invalid { field: &'static str },
        Busy,
        Timeout,
        ShuttingDown,
        UnknownMaster,
        Entropy,
        LocalStore,
        Runtime,
        ShutdownUnclean,
    }
);

pub use config::{AttentionFeed, RuntimeConfig};
pub use credentials::KeyStoreCredentials;
pub use events::{EventStream, LocalStoreOperation, RuntimeEvent};
pub use handle::ClientHandle;
pub use registry::{Invite, MasterKey};
pub use runtime::ClientRuntime;
pub use snapshot::{ClientSnapshot, MasterSnapshot, OutboxWriteCounts, OutboxWriteState};
pub use stores::{MemoryRegistry, RuntimeStores};

mod config;
mod connection;
mod credentials;
mod error;
mod events;
mod handle;
mod owner;
mod registry;
mod runtime;
mod snapshot;
mod stores;
mod worker;

pub mod prelude;
pub mod re_exports;
