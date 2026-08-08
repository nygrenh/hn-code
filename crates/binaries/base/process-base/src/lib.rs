#![forbid(unsafe_code)]

pub use clap;
pub use runtime_base;
pub use tracing_subscriber;

pub mod prelude {
    pub use clap::Parser;
    pub use observe_base::tracing::{debug, error, info, instrument, trace, warn};
    pub use observe_base::tracing_error::SpanTrace;
    pub use runtime_base::tokio;
}

pub mod re_exports {
    pub use clap;
    pub use tracing_subscriber;
}
