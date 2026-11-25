//! Price caps typed as dollars per million tokens, stored per token.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::CostView;

/// Decimal places of a per-million price that are whole pico-USD per token.
const PLACES: usize = 6;
const SCALE: u64 = 1_000_000;

/// Parses `$`-optional dollars per million tokens into a per-token amount.
///
/// `None` for anything but a non-negative decimal with at most six places.
pub(crate) fn parse_per_mtok(text: &str) -> Option<CostView> {
    let text = text.trim();
    let text = text.strip_prefix('$').unwrap_or(text);
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if (whole.is_empty() && fraction.is_empty())
        || !digits(whole)
        || !digits(fraction)
        || fraction.len() > PLACES
    {
        return None;
    }
    let whole: u64 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let fraction: u64 = format!("{fraction:0<PLACES$}").parse().ok()?;
    let pico = whole.checked_mul(SCALE)?.checked_add(fraction)?;
    Some(CostView::from_pico(pico))
}

/// A per-token amount as dollars per million tokens, without trailing zeros.
pub(crate) fn per_mtok_text(cost: CostView) -> String {
    let pico = cost.pico();
    let whole = pico / SCALE;
    let fraction = format!("{:0PLACES$}", pico % SCALE);
    let fraction = fraction.trim_end_matches('0');
    if fraction.is_empty() {
        whole.to_string()
    } else {
        format!("{whole}.{fraction}")
    }
}
