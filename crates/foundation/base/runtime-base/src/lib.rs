//! Task lifecycle primitives and a small Tokio facade for runtime-owning hn-code
//! crates.
//!
//! - [`CancellationToken`]: hierarchical cancellation shared by owners and
//!   their children.
//! - [`TaskOwner`]: a bounded set of owned async tasks with cancel, drain,
//!   abort and join. Nothing it spawns is detached.
//! - [`BlockingPool`]: bounded isolation for blocking filesystem, process and
//!   CPU work; a full pool returns [`ErrorKind::Busy`].
//!
//! There is no process-global state: every task and every blocking job has a
//! caller-held owner. Domain and client-state crates stay runtime-neutral.
#![forbid(unsafe_code)]

pub use crate::{
    blocking::{BlockingPool, BlockingPoolLimits, Measured, PoolStats},
    cancel::CancellationToken,
    task_owner::{ShutdownReport, TaskOwner},
};

error_base::define_error!(
    Error,
    ErrorKind,
    runtime_err {
        Busy,
        ShuttingDown,
        QueueTimeout,
        NoRuntime,
        InvalidLimits,
        TaskFailed { task: &'static str },
        TaskPanicked { task: &'static str },
        TaskAborted { task: &'static str },
        ShutdownTimeout { running: usize },
        ShutdownUnclean { failed: usize, aborted: usize },
    }
);

mod blocking;
mod cancel;
mod task_owner;

/// Upstream Tokio items exposed at application, transport, and test
/// boundaries; adding another item is an explicit API decision.
///
/// Prefer [`TaskOwner`] over [`tokio::spawn`]: a raw spawn has no owner.
pub mod tokio {
    #[cfg(feature = "rt")]
    pub use ::tokio::spawn;

    #[cfg(feature = "macros")]
    pub use ::tokio::test;

    #[cfg(feature = "net")]
    pub mod net {
        //! Tokio TCP types used by the transport crates.
        pub use ::tokio::net::{TcpListener, TcpStream};
    }

    #[cfg(feature = "time")]
    pub mod time {
        //! Tokio deadline types.
        pub use ::tokio::time::{Instant, timeout_at};
    }

    #[cfg(feature = "rt")]
    pub mod runtime {
        //! The Tokio runtime type for executables.
        pub use ::tokio::runtime::Runtime;
    }

    #[cfg(feature = "sync")]
    pub mod sync {
        //! Tokio semaphore types.
        pub use ::tokio::sync::{OwnedSemaphorePermit, Semaphore};
    }
}

/// Commonly used runtime imports.
pub mod prelude;

/// Explicit compatibility exports for the supported runtime facade.
pub mod re_exports;
