use crate::prelude::*;

use std::{
    fmt,
    str::FromStr,
    time::{Duration, SystemTime},
};

/// A UTC instant as whole Unix epoch milliseconds.
///
/// The value is always within `0 ..= Timestamp::MAX.unix_millis()`.
#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Timestamp(i64);

impl Timestamp {
    /// The latest representable instant, `9999-12-31T23:59:59.999Z`.
    pub const MAX: Self = Self(253_402_300_799_999);
    /// The Unix epoch, `1970-01-01T00:00:00.000Z`.
    pub const UNIX_EPOCH: Self = Self(0);

    /// Creates a timestamp from Unix epoch milliseconds.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::OutOfRange`] for a negative value or one after
    /// [`Timestamp::MAX`].
    pub fn from_unix_millis(millis: i64) -> Result<Self, Error> {
        if (0..=Self::MAX.0).contains(&millis) {
            Ok(Self(millis))
        } else {
            Err(time_err!(
                OutOfRange,
                "timestamp is outside the supported range"
            ))
        }
    }

    /// Returns the current system time, truncated to milliseconds.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Clock`] when the system clock is before the Unix
    /// epoch and [`ErrorKind::OutOfRange`] when it is after [`Timestamp::MAX`].
    pub fn now() -> Result<Self, Error> {
        let since_epoch = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(|error| time_err!(Clock, "system clock is before the unix epoch", error))?;
        let millis = i64::try_from(since_epoch.as_millis()).map_err(|error| {
            time_err!(
                OutOfRange,
                "timestamp is outside the supported range",
                error
            )
        })?;
        Self::from_unix_millis(millis)
    }

    /// Returns Unix epoch milliseconds.
    pub const fn unix_millis(self) -> i64 {
        self.0
    }

    /// Adds `duration`, or returns `None` past [`Timestamp::MAX`].
    pub fn checked_add(self, duration: Duration) -> Option<Self> {
        let millis = i64::try_from(duration.as_millis()).ok()?;
        Self::from_unix_millis(self.0.checked_add(millis)?).ok()
    }

    /// Subtracts `duration`, or returns `None` before the epoch.
    pub fn checked_sub(self, duration: Duration) -> Option<Self> {
        let millis = i64::try_from(duration.as_millis()).ok()?;
        Self::from_unix_millis(self.0.checked_sub(millis)?).ok()
    }

    /// Returns the time elapsed since `earlier`, or zero if `earlier` is later.
    pub fn saturating_duration_since(self, earlier: Self) -> Duration {
        let millis = self.0.saturating_sub(earlier.0).max(0).unsigned_abs();
        Duration::from_millis(millis)
    }
}

impl TryFrom<i64> for Timestamp {
    type Error = Error;

    fn try_from(millis: i64) -> Result<Self, Error> {
        Self::from_unix_millis(millis)
    }
}

impl From<Timestamp> for i64 {
    fn from(timestamp: Timestamp) -> Self {
        timestamp.0
    }
}

impl fmt::Display for Timestamp {
    /// Formats as `YYYY-MM-DDTHH:MM:SS.mmmZ`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::civil::write_rfc3339(formatter, self.0)
    }
}

impl fmt::Debug for Timestamp {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Timestamp({self})")
    }
}

impl FromStr for Timestamp {
    type Err = Error;

    /// Parses exactly the [`Display`](fmt::Display) form.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidFormat`] for any other shape (offsets other
    /// than `Z`, missing or extra fraction digits, invalid calendar fields) and
    /// [`ErrorKind::OutOfRange`] for a date before the epoch.
    fn from_str(text: &str) -> Result<Self, Error> {
        Self::from_unix_millis(crate::civil::parse_rfc3339(text)?)
    }
}
