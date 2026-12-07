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
        Self {
            now: Timestamp::now().ok(),
            offset: UtcOffset::current_local_offset().unwrap_or(UtcOffset::UTC),
        }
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
