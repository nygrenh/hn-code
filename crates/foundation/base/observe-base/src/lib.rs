#![forbid(unsafe_code)]

pub use tracing;
#[cfg(feature = "error-context")]
pub use tracing_error;

pub mod prelude {
    pub use tracing::{debug, error, info, instrument, trace, warn};
    #[cfg(feature = "error-context")]
    pub use tracing_error::SpanTrace;
}

pub mod re_exports {
    pub use tracing;
    #[cfg(feature = "error-context")]
    pub use tracing_error;
}
