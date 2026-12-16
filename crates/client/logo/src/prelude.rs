//! Common imports.

pub(crate) use std::time::Duration;

/// Milliseconds, the unit every authored timing is written in.
pub(crate) const fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}
