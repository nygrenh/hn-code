//! The dim usage line under a finished turn's footer.
use crate::prelude::*;

use client_state::view::{TurnView, format_usd};

/// `in 12.3k · out 1.1k · reason 800 · cache 2.0k · $0.0042 · via model`, or
/// `None` when the turn reported no usage at all.
pub(crate) fn usage_line(turn: &TurnView) -> Option<String> {
    let usage = &turn.usage;
    let served = turn.served_model().filter(|served| *served != turn.model);
    if usage.input == 0 && usage.output == 0 && usage.cost.is_none() && served.is_none() {
        return None;
    }
    let mut parts = vec![
        format!("in {}", tokens(usage.input)),
        format!("out {}", tokens(usage.output)),
    ];
    if usage.reasoning > 0 {
        parts.push(format!("reason {}", tokens(usage.reasoning)));
    }
    if usage.cache_read > 0 {
        parts.push(format!("cache {}", tokens(usage.cache_read)));
    }
    if let Some(cost) = usage.cost {
        parts.push(format_usd(cost));
    }
    if let Some(served) = served {
        parts.push(format!("via {served}"));
    }
    Some(parts.join(" · "))
}

/// A token count: exact below 1000, else one decimal with `k` or `M`.
pub(crate) fn tokens(count: u64) -> String {
    if count < 1_000 {
        return count.to_string();
    }
    // Tenths of a thousand, rounded half up; 999.95k and above shows as millions.
    let tenths = count.saturating_add(50) / 100;
    if tenths < 10_000 {
        return format!("{}.{}k", tenths / 10, tenths % 10);
    }
    let tenths = count.saturating_add(50_000) / 100_000;
    format!("{}.{}M", tenths / 10, tenths % 10)
}

pub(crate) fn usage_rows(turn: &TurnView, width: WrapWidth) -> Vec<Row> {
    usage_line(turn).map_or_else(Vec::new, |line| {
        crate::text::wrap_rows(&line, width, RowStyle::Dim)
    })
}
