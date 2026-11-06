//! The 1-based event sequence number.
use crate::prelude::*;

use std::fmt;

/// A 1-based position in a session's event chain.
#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct EventSeq(u64);

impl EventSeq {
    /// The genesis position.
    pub const FIRST: Self = Self(1);

    /// Wraps a stored sequence number.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidHeader`] for `0`.
    pub fn new(seq: u64) -> Result<Self, Error> {
        if seq == 0 {
            return Err(records_err!(
                InvalidHeader { field: "seq" },
                "event sequence must be at least 1"
            ));
        }
        Ok(Self(seq))
    }

    /// Returns the sequence number.
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Returns `true` for the genesis position.
    pub const fn is_first(self) -> bool {
        self.0 == 1
    }

    /// Returns the following position.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::SequenceOverflow`] after `u64::MAX`.
    pub fn next(self) -> Result<Self, Error> {
        self.0
            .checked_add(1)
            .map(Self)
            .ok_or_else(|| records_err!(SequenceOverflow, "event sequence overflowed"))
    }
}

impl fmt::Debug for EventSeq {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "EventSeq({})", self.0)
    }
}

impl fmt::Display for EventSeq {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

impl TryFrom<u64> for EventSeq {
    type Error = Error;

    fn try_from(seq: u64) -> Result<Self, Error> {
        Self::new(seq)
    }
}

impl From<EventSeq> for u64 {
    fn from(seq: EventSeq) -> Self {
        seq.0
    }
}
