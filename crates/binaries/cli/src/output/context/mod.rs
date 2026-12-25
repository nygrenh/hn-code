//! How much of the model's space a session uses, as text and JSON.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::view::{
    ContextUsage, SessionView, SummaryHold, TokenBasis, UsageFreshness, UsageWindow,
};
use serde_json::{Value, json};

/// Columns of the bar.
const BAR: usize = 40;

/// The details, one line each. `view` says more about the conversation.
pub(crate) fn context_lines(
    usage: Option<(&ContextUsage, UsageFreshness)>,
    view: Option<&SessionView>,
) -> Vec<String> {
    let Some((usage, freshness)) = usage else {
        return vec![client_present::context_unknown().to_owned()];
    };
    let summary = client_present::context_usage(usage, freshness);
    let title = client_present::context_title();
    let mut lines = vec![format!("{title}: {}", summary.text)];
    lines.extend(
        summary
            .percent
            .map(|percent| client_present::context_bar(percent, BAR)),
    );
    let details: Vec<_> = client_present::context_details(usage, view)
        .into_iter()
        .map(|line| {
            let inset = if line.part { "    " } else { "  " };
            (format!("{inset}{}", line.label), line.value)
        })
        .collect();
    let width = details.iter().map(|(label, _)| label.len()).max();
    let width = width.unwrap_or_default();
    lines.extend(
        details
            .iter()
            .map(|(label, value)| format!("{label:<width$}  {value}")),
    );
    lines.extend(client_present::context_advice(usage));
    lines
}

pub(crate) fn context(usage: &ContextUsage) -> Value {
    let window = match usage.window {
        UsageWindow::Known {
            tokens,
            source,
            used_percent,
            ..
        } => json!({
            "tokens": tokens,
            "source": source.wire_name(),
            "used_percent": used_percent,
        }),
        UsageWindow::Unknown { .. } => Value::Null,
    };
    let (hold, until) = match usage.hold {
        SummaryHold::None => (None, None),
        SummaryHold::UntilFull => (Some("undone"), Some(usage.input_limit)),
        SummaryHold::Until(tokens) => (Some("failed"), Some(tokens)),
    };
    json!({
        "used_tokens": usage.used,
        "exact": usage.basis == TokenBasis::Reported,
        "window": window,
        "level": usage.level.wire_name(),
        "reply_reserve_tokens": usage.reply_reserve,
        "summary_at_tokens": usage.summary_at,
        "summary_hold": hold.map(|why| json!({ "after": why, "until_tokens": until })),
        "cached_tokens": usage.cached,
        "parts": {
            "instructions": usage.parts.instructions,
            "summary_or_plan": usage.parts.root,
            "conversation": usage.parts.conversation,
            "latest_results": usage.parts.latest_results,
        },
        "input_limit_tokens": usage.input_limit,
        "model": usage.model,
        "profile": usage.profile.to_string(),
        "leaf": usage.leaf.map(|turn| turn.to_string()),
        "as_of_seq": usage.head_seq,
    })
}
