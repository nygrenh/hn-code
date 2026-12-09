//! System clock facts passed to the shared time formatters.
use crate::prelude::*;

use client_present::re_exports::UtcOffset;
use client_state::re_exports::Timestamp;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Clock {
    now: Option<Timestamp>,
    pub(crate) offset: UtcOffset,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            now: None,
            offset: UtcOffset::UTC,
        }
    }
}

impl Clock {
    pub(crate) fn read() -> Self {
        let offset = UtcOffset::current_local_offset().unwrap_or_else(|error| {
            tracing::warn!(%error, "local timezone unavailable, displaying UTC");
            UtcOffset::UTC
        });
        Self { now: None, offset }
    }

    pub(crate) const fn sample_at(self, now: Option<Timestamp>) -> Self {
        Self { now, ..self }
    }

    pub(crate) fn when(self, at: Timestamp) -> String {
        self.now.map_or_else(
            || client_present::absolute(at, self.offset),
            |now| client_present::when(now, at, self.offset),
        )
    }

    pub(crate) fn expiry(self, at: Timestamp) -> String {
        self.now.map_or_else(
            || client_present::absolute(at, self.offset),
            |now| client_present::expires(now, at, self.offset),
        )
    }
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    use super::*;

    #[test]
    fn a_fresh_frame_dates_recent_events_and_preserves_future_deadlines() {
        let before = Timestamp::from_unix_millis(100_000).unwrap();
        let event = Timestamp::from_unix_millis(110_000).unwrap();
        let render = Timestamp::from_unix_millis(111_000).unwrap();
        let deadline = Timestamp::from_unix_millis(230_000).unwrap();
        let offset = UtcOffset::from_hms(2, 0, 0).unwrap();
        let prior = Clock {
            now: Some(before),
            offset,
        };
        assert_eq!(prior.when(event), "in under a minute");
        let clock = prior.sample_at(Some(render));
        assert_eq!(clock.when(event), "just now");
        assert_eq!(clock.when(deadline), "in 1 minute");
        assert_eq!(clock.expiry(deadline), "Expires in 1 minute");
        assert_eq!(clock.offset, offset);
    }
}
