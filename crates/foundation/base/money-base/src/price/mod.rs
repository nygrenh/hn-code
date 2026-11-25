use crate::prelude::*;

use crate::decimal::{self, PICO_PER_USD};
use std::{fmt, str::FromStr};

/// A provider's per-unit price.
///
/// [`Price::parse`] never yields `Fixed(PicoUsd::ZERO)`; use
/// [`Price::from_amount`] to keep that normal form when constructing.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Price {
    /// No charge (`"0"`).
    Free,
    /// A fixed nonzero amount per unit.
    Fixed(PicoUsd),
    /// Decided per request by the provider (`"-1"`, e.g. routers).
    Dynamic,
}

impl Price {
    /// Returns `Free` for zero and `Fixed` otherwise.
    pub const fn from_amount(amount: PicoUsd) -> Self {
        if amount.is_zero() {
            Self::Free
        } else {
            Self::Fixed(amount)
        }
    }

    /// Returns the per-unit amount; `None` for a dynamic price.
    pub const fn amount(self) -> Option<PicoUsd> {
        match self {
            Self::Free => Some(PicoUsd::ZERO),
            Self::Fixed(amount) => Some(amount),
            Self::Dynamic => None,
        }
    }

    /// Parses provider price text: `"-1"` is dynamic, otherwise a non-negative
    /// decimal as in [`PicoUsd::parse_decimal`]. An amount that rounds to zero is free.
    ///
    /// # Errors
    ///
    /// Same categories as [`PicoUsd::parse_decimal`]; [`ErrorKind::Negative`]
    /// covers every negative value other than exactly `-1`.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let parsed = decimal::parse(text)?;
        if parsed.negative {
            if parsed.exact && parsed.pico == PICO_PER_USD {
                return Ok(Self::Dynamic);
            }
            return Err(money_err!(Negative, "price is negative"));
        }
        Ok(Self::from_amount(PicoUsd::from_pico(parsed.pico)))
    }
}

impl From<PicoUsd> for Price {
    fn from(amount: PicoUsd) -> Self {
        Self::from_amount(amount)
    }
}

impl fmt::Display for Price {
    /// Formats as the provider text form: `0`, a decimal amount, or `-1`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Free => formatter.write_str("0"),
            Self::Fixed(amount) => fmt::Display::fmt(amount, formatter),
            Self::Dynamic => formatter.write_str("-1"),
        }
    }
}

impl FromStr for Price {
    type Err = Error;

    /// Same as [`Price::parse`].
    ///
    /// # Errors
    ///
    /// See [`Price::parse`].
    fn from_str(text: &str) -> Result<Self, Error> {
        Self::parse(text)
    }
}
