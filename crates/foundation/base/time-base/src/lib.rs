//! Timestamp types used at Tau boundaries.
//!
//! Public APIs use Tau's [`Timestamp`] instead of exposing the replaceable
//! `time` representation or its error types.
#![forbid(unsafe_code)]

use time::OffsetDateTime;

error_base::define_error!(Error, ErrorKind, time_err { InvalidTimestamp });

/// An absolute timestamp used by domain events and wire DTOs.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Timestamp(OffsetDateTime);

impl Timestamp {
    /// The Unix epoch.
    pub const UNIX_EPOCH: Self = Self(OffsetDateTime::UNIX_EPOCH);

    /// Creates a timestamp from whole Unix seconds.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidTimestamp`] when `seconds` cannot be
    /// represented by Tau's timestamp range.
    pub fn from_unix_timestamp(seconds: i64) -> Result<Self, Error> {
        OffsetDateTime::from_unix_timestamp(seconds)
            .map(Self)
            .map_err(|error| time_err!(InvalidTimestamp, "timestamp is invalid", error,))
    }

    /// Returns the current UTC timestamp.
    pub fn now_utc() -> Self {
        Self(OffsetDateTime::now_utc())
    }

    /// Returns whole Unix seconds.
    pub const fn unix_timestamp(self) -> i64 {
        self.0.unix_timestamp()
    }

    /// Returns the nanosecond within the current second.
    pub const fn nanosecond(self) -> u32 {
        self.0.nanosecond()
    }

    /// Replaces the nanosecond component.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidTimestamp`] when `nanosecond` is outside
    /// the valid range.
    pub fn replace_nanosecond(self, nanosecond: u32) -> Result<Self, Error> {
        self.0
            .replace_nanosecond(nanosecond)
            .map(Self)
            .map_err(|error| time_err!(InvalidTimestamp, "timestamp is invalid", error,))
    }
}

/// Commonly used Tau time imports.
pub mod prelude;

/// Explicit compatibility exports for the supported time surface.
pub mod re_exports;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_round_trips_boundary_components() {
        let timestamp = Timestamp::from_unix_timestamp(42)
            .unwrap()
            .replace_nanosecond(7)
            .unwrap();
        assert_eq!(timestamp.unix_timestamp(), 42);
        assert_eq!(timestamp.nanosecond(), 7);
        assert_eq!(Timestamp::UNIX_EPOCH.unix_timestamp(), 0);
    }

    #[test]
    fn timestamp_reports_invalid_boundary_values() {
        let error = Timestamp::from_unix_timestamp(i64::MAX).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidTimestamp);

        let error = Timestamp::UNIX_EPOCH
            .replace_nanosecond(1_000_000_000)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidTimestamp);
        assert!(!error.to_string().is_empty());
    }
}
