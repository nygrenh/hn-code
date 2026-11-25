use crate::prelude::*;

use crate::decimal::{self, PICO_PER_USD};
use std::{fmt, str::FromStr};

/// A non-negative amount of money in whole picodollars (10⁻¹² USD).
///
/// The range is `0 ..= PicoUsd::MAX` (about 18.4 million USD). Its text form is
/// a plain decimal USD amount without trailing fraction zeros, e.g. `"1.5"`.
#[derive(Clone, Copy, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PicoUsd(u64);

impl PicoUsd {
    /// The largest representable amount, `18446744.073709551615` USD.
    pub const MAX: Self = Self(u64::MAX);
    /// Zero USD.
    pub const ZERO: Self = Self(0);

    /// Creates an amount from whole picodollars.
    pub const fn from_pico(pico: u64) -> Self {
        Self(pico)
    }

    /// Returns whole picodollars.
    pub const fn as_pico(self) -> u64 {
        self.0
    }

    /// Returns whether the amount is zero.
    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// Adds `other`, or returns `None` past [`PicoUsd::MAX`].
    pub const fn checked_add(self, other: Self) -> Option<Self> {
        match self.0.checked_add(other.0) {
            Some(pico) => Some(Self(pico)),
            None => None,
        }
    }

    /// Adds `other`, clamping at [`PicoUsd::MAX`].
    pub const fn saturating_add(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0))
    }

    /// Multiplies by a unit count, or returns `None` past [`PicoUsd::MAX`].
    pub const fn checked_mul(self, units: u64) -> Option<Self> {
        match self.0.checked_mul(units) {
            Some(pico) => Some(Self(pico)),
            None => None,
        }
    }

    /// Parses a non-negative decimal USD amount such as `"0.0001"` or `"1e-6"`.
    ///
    /// Digits below one picodollar round half-up. A leading `+`, whitespace,
    /// `NaN` and infinities are rejected.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::TooLong`] for text longer than
    /// [`MAX_DECIMAL_BYTES`](crate::MAX_DECIMAL_BYTES), [`ErrorKind::InvalidFormat`]
    /// for malformed text, [`ErrorKind::Negative`] for a negative amount and
    /// [`ErrorKind::OutOfRange`] above [`PicoUsd::MAX`].
    pub fn parse_decimal(text: &str) -> Result<Self, Error> {
        let parsed = decimal::parse(text)?;
        if parsed.negative {
            return Err(money_err!(Negative, "amount is negative"));
        }
        Ok(Self(parsed.pico))
    }
}

impl From<u64> for PicoUsd {
    fn from(pico: u64) -> Self {
        Self(pico)
    }
}

impl From<PicoUsd> for u64 {
    fn from(amount: PicoUsd) -> Self {
        amount.0
    }
}

impl fmt::Display for PicoUsd {
    /// Formats as decimal USD, e.g. `0`, `0.000001`, `12.5`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let whole = self.0 / PICO_PER_USD;
        let fraction = self.0 % PICO_PER_USD;
        if fraction == 0 {
            return write!(formatter, "{whole}");
        }
        let digits = format!("{fraction:012}");
        write!(formatter, "{whole}.{}", digits.trim_end_matches('0'))
    }
}

impl fmt::Debug for PicoUsd {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "PicoUsd({self} USD)")
    }
}

impl FromStr for PicoUsd {
    type Err = Error;

    /// Same as [`PicoUsd::parse_decimal`].
    ///
    /// # Errors
    ///
    /// See [`PicoUsd::parse_decimal`].
    fn from_str(text: &str) -> Result<Self, Error> {
        Self::parse_decimal(text)
    }
}
