//! Money amounts and catalogue prices, with one formatting rule for every UI.
use crate::prelude::*;

use std::fmt;

const PICO_PER_USD: u64 = 1_000_000_000_000;
/// Decimal places of one pico-USD.
const PICO_DIGITS: u32 = 12;
const TOKENS_PER_MILLION: u64 = 1_000_000;
/// Significant digits shown for an amount below one dollar.
const SMALL_DIGITS: u32 = 4;

/// An amount in pico-USD (10⁻¹² USD).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CostView(u64);

impl CostView {
    /// Wraps an amount in pico-USD.
    pub const fn from_pico(pico: u64) -> Self {
        Self(pico)
    }

    /// The amount in pico-USD.
    pub const fn pico(self) -> u64 {
        self.0
    }

    /// Sum, capped at the largest amount.
    #[must_use]
    pub const fn saturating_add(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0))
    }

    /// Sum of two optional amounts: a missing side adds nothing.
    pub(crate) fn add_optional(left: Option<Self>, right: Option<Self>) -> Option<Self> {
        match (left, right) {
            (Some(left), Some(right)) => Some(left.saturating_add(right)),
            (left, right) => left.or(right),
        }
    }
}

impl fmt::Display for CostView {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&format_usd(*self))
    }
}

/// Formats an amount as dollars: cents from $1 up, else four significant digits.
///
/// `$0.00`, `$12.35`, `$0.50`, `$0.0042`, `$0.000000000001`. Rounds half up.
pub fn format_usd(cost: CostView) -> String {
    let pico = cost.pico();
    if pico == 0 {
        return String::from("$0.00");
    }
    let places = if pico >= PICO_PER_USD {
        2
    } else {
        // Zeros after the point, then the significant digits.
        let zeros = PICO_DIGITS - 1 - pico.ilog10();
        (zeros + SMALL_DIGITS).clamp(2, PICO_DIGITS)
    };
    let step = u128::from(10_u64.pow(PICO_DIGITS - places));
    let rounded = (u128::from(pico) + step / 2) / step;
    let scale = u128::from(10_u64.pow(places));
    let whole = rounded / scale;
    let fraction = rounded % scale;
    let width = places as usize;
    let mut text = format!("{fraction:0width$}");
    // Keep at least cents; drop zeros the rounding left behind.
    while text.len() > 2 && text.ends_with('0') {
        text.pop();
    }
    format!("${whole}.{text}")
}

/// A catalogue price per unit (token or request).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum PriceView {
    /// No charge.
    Free,
    /// A fixed amount per unit.
    Fixed(CostView),
    /// Decided by the router per request.
    Dynamic,
    /// A price kind this build does not know.
    Unknown(u16),
}

impl PriceView {
    /// The amount per million units of a known fixed or free price, capped at the largest amount.
    pub const fn per_million(self) -> Option<CostView> {
        match self {
            Self::Free => Some(CostView::from_pico(0)),
            Self::Fixed(cost) => Some(CostView::from_pico(
                cost.pico().saturating_mul(TOKENS_PER_MILLION),
            )),
            Self::Dynamic | Self::Unknown(_) => None,
        }
    }
}
