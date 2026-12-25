//! Open `u16` codes (rule E8) and the effect bitset (rule E9).
use crate::prelude::*;

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::check::{Check, CheckMode};

pub use values::{
    ApprovalOutcome, AutoHold, BlockAbortReason, BlockKind, BranchCause, ChoiceEvidence, Effect,
    Effects, FailureClass, FileChange, FinishReason, InterruptReason, ItemState, Matcher, Mode,
    ModelCallStatus, PlanDecision, PlanStart, PolicyDecision, RecoveryReason, StopResult,
    StopScope, SummaryCause, SummaryMethod, TitleSource, ToolStatus, TurnOrigin, TurnOutcome,
    WithdrawnReason, WorkspaceOutcome,
};

/// Defines an open code enum: registered variants plus `Unknown(u16)`.
///
/// Contract: values are append-only and never reused; `0` is reserved and
/// decodes as `Unknown(0)`. Readers never reject a value; writers may only
/// write registered variants (checked in [`CheckMode::Write`]).
macro_rules! open_code {
    (
        $(#[$meta:meta])*
        $name:ident {
            $( $(#[$variant_meta:meta])* $variant:ident = $value:literal ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
        pub enum $name {
            $( $(#[$variant_meta])* $variant, )+
            /// A value this build does not know; preserved verbatim.
            Unknown(u16),
        }

        impl $name {
            /// Every registered variant in code order.
            pub const REGISTERED: &'static [Self] = &[$( Self::$variant ),+];

            /// Maps a stored code; unregistered values become `Unknown`.
            pub const fn from_code(code: u16) -> Self {
                match code {
                    $( $value => Self::$variant, )+
                    other => Self::Unknown(other),
                }
            }

            /// Returns the stored code.
            pub const fn code(self) -> u16 {
                match self {
                    $( Self::$variant => $value, )+
                    Self::Unknown(code) => code,
                }
            }
        }

        impl From<u16> for $name {
            fn from(code: u16) -> Self {
                Self::from_code(code)
            }
        }

        impl From<$name> for u16 {
            fn from(value: $name) -> Self {
                value.code()
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: ::serde::Serializer,
            {
                serializer.serialize_u16(self.code())
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: ::serde::Deserializer<'de>,
            {
                <u16 as ::serde::Deserialize>::deserialize(deserializer).map(Self::from_code)
            }
        }

        impl $crate::check::Check for $name {
            fn check(&self, mode: $crate::check::CheckMode) -> Result<(), Error> {
                match (mode, self) {
                    ($crate::check::CheckMode::Write, Self::Unknown(value)) => Err(records_err!(
                        UnregisteredCode { code: stringify!($name), value: *value },
                        concat!("cannot write an unregistered ", stringify!($name), " code")
                    )),
                    _ => Ok(()),
                }
            }
        }
    };
}

mod values;

/// A set of [`Effect`] bits; unknown bits are preserved on read.
#[derive(Clone, Copy, Default, Eq, Hash, PartialEq)]
pub struct EffectSet(u32);

impl EffectSet {
    /// Every registered effect bit.
    pub const KNOWN: Self = Self(0b11_1111);

    /// Wraps stored bits, keeping unknown ones.
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    /// Returns the stored bits.
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Returns `true` when `effect` is a registered effect present in the set.
    pub fn contains(self, effect: Effect) -> bool {
        effect.bit().is_some_and(|bit| self.0 & bit != 0)
    }

    /// Returns the set with `effect` added; unregistered effects are ignored.
    #[must_use]
    pub fn with(self, effect: Effect) -> Self {
        Self(self.0 | effect.bit().unwrap_or_default())
    }

    /// Returns `true` when a bit outside [`EffectSet::KNOWN`] is set.
    pub const fn has_unknown_bits(self) -> bool {
        self.0 & !Self::KNOWN.0 != 0
    }
}

impl fmt::Debug for EffectSet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "EffectSet({:#b})", self.0)
    }
}

impl Serialize for EffectSet {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u32(self.0)
    }
}

impl<'de> Deserialize<'de> for EffectSet {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        u32::deserialize(deserializer).map(Self)
    }
}

impl Check for EffectSet {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        if mode == CheckMode::Write && self.has_unknown_bits() {
            return Err(records_err!(
                InvalidField { field: "effects" },
                "cannot write an unregistered effect bit"
            ));
        }
        Ok(())
    }
}

impl Effect {
    /// Returns this effect's bit in an [`EffectSet`], if registered.
    pub const fn bit(self) -> Option<u32> {
        match self.code() {
            code @ 1..=6 => Some(1 << (code - 1)),
            _ => None,
        }
    }
}
