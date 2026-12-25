//! What is said about the space a session uses, for every level and basis.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::re_exports::ProfileId;
use client_state::view::{
    ContextUsage, SummaryHold, TokenBasis, UsageFreshness, UsageLevel, UsageParts, UsageWindow,
    WindowSource,
};

use crate::{context_advice, context_bar, context_details, context_usage, tokens};

/// 53k of 128k tokens, 16k of them kept for the reply.
pub(super) fn usage(used: u64, level: UsageLevel, basis: TokenBasis) -> ContextUsage {
    ContextUsage {
        window: UsageWindow::Known {
            tokens: 128_000,
            source: WindowSource::Catalogue,
            used_percent: u16::try_from(used * 100 / 128_000).unwrap_or(u16::MAX),
            summary_percent: 76,
        },
        used,
        basis,
        input_limit: 112_000,
        reply_reserve: 16_000,
        summary_reserve: 14_000,
        hold: SummaryHold::None,
        summary_at: 98_000,
        until_summary: 98_000_u64.saturating_sub(used),
        level,
        cached: Some(47_000),
        parts: UsageParts {
            instructions: 6_000,
            root: 0,
            conversation: used.saturating_sub(15_000),
            latest_results: 9_000,
        },
        head_seq: 1,
        leaf: None,
        root: None,
        profile: ProfileId::from_bytes([1; 16]),
        model: String::from("model"),
    }
}

/// The same count without a window size.
pub(super) fn unknown_window(used: u64) -> ContextUsage {
    ContextUsage {
        window: UsageWindow::Unknown { assumed: 174_762 },
        reply_reserve: 0,
        ..usage(used, UsageLevel::Due, TokenBasis::Adjusted)
    }
}

#[test]
fn counts_stay_short() {
    for (count, text) in [
        (0, "0"),
        (950, "950"),
        (1_000, "1k"),
        (6_120, "6.1k"),
        (9_960, "10k"),
        (53_400, "53k"),
        (999_499, "999k"),
        (999_500, "1M"),
        (1_240_000, "1.2M"),
    ] {
        assert_eq!(tokens(count), text);
    }
}

#[test]
fn every_level_has_words_and_a_mark() {
    let said = |used, level| {
        let summary = context_usage(
            &usage(used, level, TokenBasis::Adjusted),
            UsageFreshness::Current,
        );
        (summary.figure, summary.text, summary.status, summary.mark)
    };
    let expected = |figure: &str, text: &str, status: &str, mark| {
        (figure.to_owned(), text.to_owned(), status.to_owned(), mark)
    };
    assert_eq!(
        said(53_000, UsageLevel::Plenty),
        expected("41%", "41% used", "space 41%", None)
    );
    assert_eq!(
        said(86_000, UsageLevel::Near),
        expected(
            "67%",
            "67% used, about 26k tokens left",
            "space 67% !",
            Some("!")
        )
    );
    assert_eq!(
        said(100_000, UsageLevel::Due),
        expected(
            "78%",
            "78% used, almost full, about 12k tokens left",
            "space 78% ! almost full",
            Some("!")
        )
    );
    assert_eq!(
        said(112_000, UsageLevel::Full),
        expected("87%", "Full, 87% used", "space full x", Some("x"))
    );
}

#[test]
fn after_an_undo_automatic_summaries_wait_until_the_space_is_full() {
    let mut held = usage(103_000, UsageLevel::Near, TokenBasis::Adjusted);
    held.hold = SummaryHold::UntilFull;
    held.summary_at = held.input_limit;
    held.until_summary = 9_000;
    let summary = context_usage(&held, UsageFreshness::Current);
    let words = "80% used, automatic summaries wait until it is full";
    assert_eq!(summary.text, words);
    assert_eq!(summary.status, "space 80% ! summaries paused");
    let advice = context_advice(&held).unwrap_or_default();
    assert!(advice.contains("until the space is full, after about 9k more tokens"));
    // There is nothing to say about it in the status line while space is left.
    held.level = UsageLevel::Plenty;
    let summary = context_usage(&held, UsageFreshness::Current);
    assert_eq!(summary.status, "space 80%");
    assert!(context_advice(&held).is_some());
    // Full again: the next one is due, and nothing is held back any more.
    held.level = UsageLevel::Due;
    held.used = held.input_limit;
    let summary = context_usage(&held, UsageFreshness::Current);
    assert_eq!(summary.status, "space 80% ! full");
    let advice = context_advice(&held).unwrap_or_default();
    assert!(advice.contains("before its next response"), "{advice}");
}

#[test]
fn only_estimates_say_about() {
    let near = |basis| {
        context_usage(
            &usage(86_000, UsageLevel::Near, basis),
            UsageFreshness::Current,
        )
        .text
    };
    assert_eq!(near(TokenBasis::Reported), "67% used, 26k tokens left");
    assert_eq!(
        near(TokenBasis::Estimated),
        "About 67% used, about 26k tokens left"
    );
}

#[test]
fn an_unknown_window_gets_no_percentage() {
    let usage = unknown_window(52_000);
    let summary = context_usage(&usage, UsageFreshness::Current);
    assert_eq!(summary.figure, "52k");
    assert_eq!(summary.text, "About 52k tokens used, window size unknown");
    assert_eq!(summary.status, "about 52k tokens used");
    assert_eq!((summary.percent, summary.mark), (None, None));
    let details = context_details(&usage, None);
    assert!(details.iter().all(|line| !line.value.contains('%')));
    assert!(details.iter().all(|line| line.label != "Left"));
    assert!(context_advice(&usage).is_some_and(|text| text.contains("window size")));
}

#[test]
fn an_old_value_says_so() {
    let usage = usage(53_000, UsageLevel::Plenty, TokenBasis::Reported);
    let summary = context_usage(&usage, UsageFreshness::Stale);
    assert!(summary.stale);
    assert_eq!(summary.text, "41% used (updating)");
    assert_eq!(summary.status, "space 41% (updating)");
}

#[test]
fn details_add_up_and_the_advice_names_the_summary() {
    let mut usage = usage(53_000, UsageLevel::Due, TokenBasis::Adjusted);
    let lines = |usage: &ContextUsage| {
        context_details(usage, None)
            .into_iter()
            .map(|line| (line.label, line.value))
            .collect::<Vec<_>>()
    };
    let expected = [
        ("Used", "about 53k of 128k tokens (41%)"),
        ("Instructions and tools", "about 6k"),
        ("Conversation", "about 38k"),
        ("Latest results", "about 9k"),
        ("Left", "about 59k"),
        ("Kept for the reply", "16k"),
        ("Reused from cache", "47k (last request)"),
        ("Window size", "From the model catalogue"),
    ]
    .map(|(label, value)| (label, value.to_owned()));
    assert_eq!(lines(&usage), expected);
    usage.parts.root = 3_000;
    assert!(lines(&usage).contains(&("Summary or plan", String::from("about 3k"))));
    for (level, wanted) in [
        (UsageLevel::Due, "summarises the older messages"),
        (UsageLevel::Full, "start a new session"),
    ] {
        usage.level = level;
        let said = context_advice(&usage).unwrap_or_default();
        assert!(said.contains(wanted), "{said}");
    }
    let mut near = super::context::usage(86_000, UsageLevel::Near, TokenBasis::Adjusted);
    let said = |usage: &ContextUsage| context_advice(usage).unwrap_or_default();
    assert_eq!(
        said(&near),
        "The model summarises the older messages by itself after about 12k more tokens."
    );
    near.hold = SummaryHold::Until(98_000);
    assert!(said(&near).starts_with("The last automatic summary failed."));
    near.level = UsageLevel::Plenty;
    near.hold = SummaryHold::None;
    assert_eq!(context_advice(&near), None);
    usage.reply_reserve = 100_000;
    assert!(context_advice(&usage).is_some_and(|text| text.contains("reply limit")));
}

#[test]
fn the_plain_bar_is_never_longer_than_asked() {
    assert_eq!(context_bar(41, 20), "[########------------]");
    assert_eq!(context_bar(0, 4), "[----]");
    assert_eq!(context_bar(250, 4), "[####]");
}
