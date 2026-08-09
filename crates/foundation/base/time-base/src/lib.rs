//! Timestamp and duration types used at Tau boundaries.
//!
//! The complete upstream `time` module is intentionally not part of this
//! facade. Public APIs should name Tau's [`Timestamp`] or the small set of
//! explicitly supported time values below.
#![forbid(unsafe_code)]

/// An absolute timestamp used by domain events and wire DTOs.
pub type Timestamp = time::OffsetDateTime;

/// Supported time values for explicit facade imports.
pub use time::{Duration, OffsetDateTime};

/// Commonly used Tau time imports.
pub mod prelude {
    pub use crate::{Duration, OffsetDateTime, Timestamp};
}

/// Explicit compatibility exports for the supported time surface.
pub mod re_exports {
    pub use crate::{Duration, OffsetDateTime, Timestamp};
}
