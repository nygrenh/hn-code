//! A deliberately small Tokio facade for runtime-owning Tau crates.
//!
//! Domain and synchronization crates stay runtime-neutral. This crate exposes
//! only the Tokio items currently used at application, transport, and test
//! boundaries; adding another upstream item is an explicit API decision.
#![forbid(unsafe_code)]

/// The supported runtime, networking, task, and test items.
pub mod tokio {
    #[cfg(feature = "rt")]
    pub use ::tokio::spawn;

    #[cfg(feature = "macros")]
    pub use ::tokio::test;

    #[cfg(feature = "net")]
    pub mod net {
        pub use ::tokio::net::{TcpListener, TcpStream};
    }

    #[cfg(feature = "time")]
    pub mod time {
        pub use ::tokio::time::{Instant, timeout_at};
    }

    #[cfg(feature = "rt")]
    pub mod runtime {
        pub use ::tokio::runtime::Runtime;
    }

    #[cfg(feature = "sync")]
    pub mod sync {
        pub use ::tokio::sync::{OwnedSemaphorePermit, Semaphore};
    }
}

/// Commonly used runtime imports.
pub mod prelude;

/// Explicit compatibility exports for the supported runtime facade.
pub mod re_exports;
