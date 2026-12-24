//! Wording for how much of the model's window a session uses.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::view::{
    ContextSeed, ContextUsage, SessionView, TokenBasis, UsageFreshness, UsageLevel, UsageWindow,
};

use crate::{Case, summary::opening_line, window_source};

/// How much is used, for every place a client shows it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UsageSummary {
    /// The number alone, such as `41%`; tokens while the window size is unknown.
    pub figure: String,
    /// The whole statement, such as `41% used`.
    pub text: String,
    /// The short form of a status line, such as `space 41%`.
    pub status: String,
    /// What stands beside the number when space runs out.
    pub mark: Option<&'static str>,
    /// Share of the window in use; `None` while its size is unknown.
    pub percent: Option<u16>,
    /// Whether a newer value is on its way.
    pub stale: bool,
}

/// One line of the details.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UsageDetail {
    /// What is counted.
    pub label: &'static str,
    /// The count.
    pub value: String,
    /// Whether it is a part of the line before the parts.
    pub part: bool,
}

/// Title of the details.
pub const fn context_title() -> &'static str {
    "Model's space"
}

/// Shown until the first value arrives.
pub const fn context_unknown() -> &'static str {
    "How much space is used is not known yet"
}

/// A token count in at most four characters: `950`, `6.1k`, `53k`, `1.2M`.
pub fn tokens(count: u64) -> String {
    let (unit, suffix) = match count {
        0..1_000 => return count.to_string(),
        1_000..999_500 => (1_000, "k"),
        _ => (1_000_000, "M"),
    };
    let tenths = count.saturating_add(unit / 20) / (unit / 10);
    if tenths >= 100 || tenths.is_multiple_of(10) {
        return format!("{}{suffix}", count.saturating_add(unit / 2) / unit);
    }
    format!("{}.{}{suffix}", tenths / 10, tenths % 10)
}

/// What to say about `usage`. An unknown window gets no percentage.
pub fn context_usage(usage: &ContextUsage, freshness: UsageFreshness) -> UsageSummary {
    let stale = freshness == UsageFreshness::Stale;
    let (figure, mut text, mut status, mark, percent) = match usage.window {
        UsageWindow::Unknown { .. } => {
            let used = counted(usage, usage.used);
            (
                tokens(usage.used),
                Case::Sentence.apply(&format!("{used} tokens used, window size unknown")),
                format!("{used} tokens used"),
                None,
                None,
            )
        }
        UsageWindow::Known { used_percent, .. } => {
            let (text, status, mark) = known(usage, used_percent);
            let figure = format!("{used_percent}%");
            (figure, text, status, mark, Some(used_percent))
        }
    };
    let mut mark = mark;
    if usage.reads_from.is_some() {
        text.push_str(", oldest messages left out");
        status.push_str(", oldest messages left out");
        mark = mark.or(Some("!"));
    }
    if stale {
        text.push_str(" (updating)");
        status.push_str(" (updating)");
    }
    UsageSummary {
        figure,
        text,
        status,
        mark,
        percent,
        stale,
    }
}

fn known(usage: &ContextUsage, percent: u16) -> (String, String, Option<&'static str>) {
    // Without a reply of this model the share itself is an estimate.
    let about = match usage.basis {
        TokenBasis::Reported | TokenBasis::Adjusted => "",
        TokenBasis::Estimated | TokenBasis::Unknown(_) => "About ",
    };
    let used = format!("{about}{percent}% used");
    let left = format!("{} tokens left", counted(usage, left(usage).unwrap_or(0)));
    match usage.level {
        UsageLevel::Plenty | UsageLevel::Unknown(_) => (used, format!("space {percent}%"), None),
        UsageLevel::Near => (
            format!("{used}, {left}"),
            format!("space {percent}% !"),
            Some("!"),
        ),
        UsageLevel::Due => (
            format!("{used}, almost full, {left}"),
            format!("space {percent}% ! almost full"),
            Some("!"),
        ),
        UsageLevel::Full => (
            format!("Full, {percent}% used"),
            String::from("space full x"),
            Some("x"),
        ),
    }
}

/// Tokens still free beside what the reply needs; `None` while the window size is unknown.
fn left(usage: &ContextUsage) -> Option<u64> {
    match usage.window {
        UsageWindow::Known { tokens, .. } => {
            let taken = usage.reply_reserve.saturating_add(usage.used);
            Some(tokens.saturating_sub(taken))
        }
        UsageWindow::Unknown { .. } => None,
    }
}

/// `about 53k`, or `53k` when the provider reported the number.
fn counted(usage: &ContextUsage, count: u64) -> String {
    let count = tokens(count);
    match usage.basis {
        TokenBasis::Reported => count,
        TokenBasis::Adjusted | TokenBasis::Estimated | TokenBasis::Unknown(_) => {
            format!("about {count}")
        }
    }
}

/// What the space is used for, what is left and where the window size comes from. `view` says
/// more about the conversation.
pub fn context_details(usage: &ContextUsage, view: Option<&SessionView>) -> Vec<UsageDetail> {
    let line = |label, value| UsageDetail {
        label,
        value,
        part: false,
    };
    let part = |label, count| UsageDetail {
        label,
        value: format!("about {}", tokens(count)),
        part: true,
    };
    let used = counted(usage, usage.used);
    let mut details = vec![line(
        "Used",
        match usage.window {
            UsageWindow::Known {
                tokens: size,
                used_percent,
                ..
            } => format!("{used} of {} tokens ({used_percent}%)", tokens(size)),
            UsageWindow::Unknown { .. } => format!("{used} tokens"),
        },
    )];
    details.push(part("Instructions and tools", usage.parts.instructions));
    if usage.parts.root > 0 {
        let root = usage.root.zip(view);
        let root = root.and_then(|(id, view)| view.summaries.root(id));
        let label = match root.map(|root| &root.seed) {
            Some(ContextSeed::Plan) => "Accepted plan",
            Some(ContextSeed::Summary { .. }) => "Summary",
            None => "Summary or plan",
        };
        details.push(part(label, usage.parts.root));
    }
    details.push(part("Conversation", usage.parts.conversation));
    details.push(part("Latest results", usage.parts.latest_results));
    if let Some(first) = usage.reads_from {
        let message = view.and_then(|view| opening_line(view, first));
        let from = message.map_or_else(
            || String::from("The oldest messages"),
            |line| format!("Everything before \"{line}\""),
        );
        details.push(line("Left out", from));
    }
    if let Some(left) = left(usage) {
        details.push(line("Left", counted(usage, left)));
        details.push(line("Kept for the reply", tokens(usage.reply_reserve)));
    }
    if let Some(cached) = usage.cached {
        let cached = format!("{} (last request)", tokens(cached));
        details.push(line("Reused from cache", cached));
    }
    details.push(line(
        "Window size",
        match usage.window {
            UsageWindow::Known { source, .. } => window_source(source).headline.into_owned(),
            UsageWindow::Unknown { .. } => String::from("Unknown"),
        },
    ));
    details
}

/// Older messages no longer fit into a request.
pub const fn context_left_out() -> &'static str {
    "The oldest messages no longer fit, so the model does not read them. Summarise the conversation to keep what matters."
}

/// What the level means and what to do about it; `None` while there is plenty.
pub fn context_advice(usage: &ContextUsage) -> Option<&'static str> {
    if let UsageWindow::Known { tokens, .. } = usage.window
        && usage.reply_reserve > tokens / 2
    {
        return Some("The reply limit takes most of the window. Lower it in the model profile.");
    }
    if matches!(usage.window, UsageWindow::Unknown { .. }) {
        return Some("Set the window size in the model profile to see how much is left.");
    }
    if usage.reads_from.is_some() {
        return Some(context_left_out());
    }
    match usage.level {
        UsageLevel::Plenty | UsageLevel::Near | UsageLevel::Unknown(_) => None,
        UsageLevel::Due => Some(
            "When it is full, the model no longer reads the oldest messages. Summarise the conversation to free space.",
        ),
        UsageLevel::Full => Some(
            "The model may not read the oldest messages. Summarise the conversation to free space.",
        ),
    }
}

/// `[########------------]`: the share as plain characters.
pub fn context_bar(percent: u16, width: usize) -> String {
    let filled = usize::from(percent.min(100)) * width / 100;
    format!("[{}{}]", "#".repeat(filled), "-".repeat(width - filled))
}
