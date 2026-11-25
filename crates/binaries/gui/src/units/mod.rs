//! Token counts and prices as the UI shows them.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{PriceView, format_usd};

/// A token count: `950`, `12.3k`, `123k`, `1.2M`.
pub(crate) fn tokens(n: u64) -> String {
    let scaled = |div: u128, unit: &str| {
        let n = u128::from(n);
        let tenths = (n * 10 + div / 2) / div;
        if tenths >= 1000 {
            format!("{}{unit}", (n + div / 2) / div)
        } else if tenths.is_multiple_of(10) {
            format!("{}{unit}", tenths / 10)
        } else {
            format!("{}.{}{unit}", tenths / 10, tenths % 10)
        }
    };
    match n {
        0..1_000 => n.to_string(),
        // Rounds below 1000k.
        1_000..999_500 => scaled(1_000, "k"),
        _ => scaled(1_000_000, "M"),
    }
}

/// A catalogue price per million tokens: `$3.00`, `free`, `dynamic`.
pub(crate) fn per_mtok(price: PriceView) -> String {
    match price {
        PriceView::Free => "free".to_owned(),
        PriceView::Dynamic => "dynamic".to_owned(),
        other => other
            .per_million()
            .map_or_else(|| "unknown".to_owned(), format_usd),
    }
}
