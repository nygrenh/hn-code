//! The event kind number space and its registry (S3-3 §4.4).
use crate::prelude::*;

use std::{fmt, ops::RangeInclusive};

/// A `u16` event kind. Numbers are append-only and never reused.
#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct EventKind(u16);

impl EventKind {
    /// Kinds reserved for tests; production code never writes them.
    pub const TEST_RANGE: RangeInclusive<u16> = 0xF000..=0xFFFF;

    /// Wraps a stored kind number.
    pub const fn from_code(code: u16) -> Self {
        Self(code)
    }

    /// Returns the kind number.
    pub const fn code(self) -> u16 {
        self.0
    }

    /// Returns the registry entry, or `None` for a kind this build does not know.
    pub fn info(self) -> Option<&'static KindInfo> {
        crate::body::REGISTRY.iter().find(|info| info.kind == self)
    }

    /// Returns `true` for a kind in [`EventKind::TEST_RANGE`].
    pub const fn is_test_range(self) -> bool {
        self.0 >= *Self::TEST_RANGE.start()
    }
}

impl fmt::Debug for EventKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.info() {
            Some(info) => write!(formatter, "EventKind({:#06x} {})", self.0, info.name),
            None => write!(formatter, "EventKind({:#06x})", self.0),
        }
    }
}

impl From<EventKind> for u16 {
    fn from(kind: EventKind) -> Self {
        kind.0
    }
}

impl From<u16> for EventKind {
    fn from(code: u16) -> Self {
        Self(code)
    }
}

/// Whether a reader that does not know a kind may project past it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Criticality {
    /// A reader that does not know the kind must stop projecting at it.
    Critical,
    /// A reader that does not know the kind skips it.
    NonCritical,
}

/// The frozen registry entry of a known kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KindInfo {
    pub(crate) kind: EventKind,
    pub(crate) name: &'static str,
    pub(crate) criticality: Criticality,
}

impl KindInfo {
    /// The kind number.
    pub const fn kind(&self) -> EventKind {
        self.kind
    }

    /// The kind's name, as in S3-3 §4.4.
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// The kind's frozen criticality.
    pub const fn criticality(&self) -> Criticality {
        self.criticality
    }
}

/// How a reader must treat a decoded record's kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KindClass {
    /// A registered kind whose flags match the registry.
    Known(&'static KindInfo),
    /// A kind this build does not know, or one with a reserved flag bit set.
    Unknown {
        /// Critical when the CRITICAL bit or any reserved bit is set.
        criticality: Criticality,
    },
}

impl KindClass {
    /// Returns the criticality a reader must honour.
    pub const fn criticality(self) -> Criticality {
        match self {
            Self::Known(info) => info.criticality,
            Self::Unknown { criticality } => criticality,
        }
    }

    /// Classifies `kind` with header `flags`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::CriticalFlagMismatch`] for a known kind whose
    /// CRITICAL bit differs from the registry (and no reserved bit is set).
    pub fn classify(kind: EventKind, flags: EventFlags) -> Result<Self, Error> {
        if flags.has_reserved_bits() {
            return Ok(Self::Unknown {
                criticality: Criticality::Critical,
            });
        }
        let Some(info) = kind.info() else {
            let criticality = if flags.is_critical() {
                Criticality::Critical
            } else {
                Criticality::NonCritical
            };
            return Ok(Self::Unknown { criticality });
        };
        if EventFlags::for_criticality(info.criticality) != flags {
            return Err(records_err!(
                CriticalFlagMismatch { kind: kind.code() },
                format!("critical flag of {} does not match the registry", info.name)
            ));
        }
        Ok(Self::Known(info))
    }
}
