//! Record header flags.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::fmt;

use crate::Criticality;

/// Header flags: bit 0 is CRITICAL; bits 1..15 are reserved and written 0.
///
/// A reader that sees a reserved bit treats the record as an unknown critical
/// event (S3-3 §4.1).
#[derive(Clone, Copy, Default, Eq, Hash, PartialEq)]
pub struct EventFlags(u16);

impl EventFlags {
    /// The CRITICAL bit.
    pub const CRITICAL: Self = Self(1);
    /// No flag set.
    pub const NONE: Self = Self(0);
    /// Bits a v10 writer never sets.
    pub const RESERVED_BITS: u16 = !1;

    /// Wraps stored flag bits, keeping reserved ones.
    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    /// The flags a writer sets for a kind of `criticality`.
    pub const fn for_criticality(criticality: Criticality) -> Self {
        match criticality {
            Criticality::Critical => Self::CRITICAL,
            Criticality::NonCritical => Self::NONE,
        }
    }

    /// Returns the stored bits.
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Returns `true` when the CRITICAL bit is set.
    pub const fn is_critical(self) -> bool {
        self.0 & Self::CRITICAL.0 != 0
    }

    /// Returns `true` when any reserved bit is set.
    pub const fn has_reserved_bits(self) -> bool {
        self.0 & Self::RESERVED_BITS != 0
    }
}

impl fmt::Debug for EventFlags {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "EventFlags({:#06x})", self.0)
    }
}

impl From<EventFlags> for u16 {
    fn from(flags: EventFlags) -> Self {
        flags.0
    }
}

impl From<u16> for EventFlags {
    fn from(bits: u16) -> Self {
        Self(bits)
    }
}
