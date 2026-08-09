//! A narrow observation facade for Tau logging and optional span context.
//!
//! The facade intentionally exports only the macros and context type used by
//! Tau crates. Consumers should not couple their public APIs to the complete
//! upstream `tracing` or `tracing-error` module trees.
#![forbid(unsafe_code)]

/// The supported tracing macros.
pub mod tracing {
    pub use ::tracing::{debug, error, info, instrument, trace, warn};
}

#[cfg(feature = "error-context")]
/// The supported optional error-context type.
pub mod tracing_error {
    pub use ::tracing_error::SpanTrace;
}

/// Commonly used observation imports.
pub mod prelude {
    pub use crate::tracing::{debug, error, info, instrument, trace, warn};
    #[cfg(feature = "error-context")]
    pub use crate::tracing_error::SpanTrace;
}

/// Explicit compatibility exports for the supported observation surface.
pub mod re_exports {
    pub use crate::tracing::{debug, error, info, instrument, trace, warn};
    #[cfg(feature = "error-context")]
    pub use crate::tracing_error::SpanTrace;
}
