#![forbid(unsafe_code)]

pub use time;
pub type Timestamp = time::OffsetDateTime;

pub mod prelude {
    pub use crate::Timestamp;
    pub use time::{Duration, OffsetDateTime};
}

pub mod re_exports {
    pub use time::{Duration, OffsetDateTime};
}
