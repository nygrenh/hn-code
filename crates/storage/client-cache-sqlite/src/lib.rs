//! SQLite adapter of the client-state store ports over `client.db` (S3-3 §9).
//!
//! [`SqliteClientCache`] implements [`client_state::ClientRegistry`] (the master
//! registry), [`client_state::OutboxStore`] (the durable outbox with owner and
//! heartbeat) and [`client_state::ClientCache`] (cursors, catalog rows and
//! verified event records). One file holds every master of the device; the CLI
//! and the GUI may open it at the same time.
//!
//! Operations block the calling thread; async callers must use their blocking
//! pool. Handle calls wait for a cache thread, which owns a current-thread Tokio
//! runtime and the single SQLite connection, so callers need no runtime.
//! [`SqliteClientCache::reset`] removes database files directly under the sidecar
//! lock. Row types are private and validated on read and write.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    client_cache_err {
        Database,
        Busy,
        Io,
        NotFound,
        SchemaMismatch,
        Misconfigured,
        Corrupt { detail: &'static str },
        Conflict,
        Invalid { field: &'static str },
        Clock,
        Closed
    }
);

pub use store::{CacheLimits, OpenOutcome, RebuiltRegistry, SqliteClientCache};

mod cache;
mod columns;
mod error;
mod events;
mod lock;
mod outbox;
mod ports;
mod recovery;
mod registry;
mod reset;
mod store;
mod worker;

pub mod prelude;
pub mod re_exports;
