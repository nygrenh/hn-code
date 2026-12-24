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
        reads_from: None,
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
    for level in [UsageLevel::Due, UsageLevel::Full] {
        usage.level = level;
        let said = context_advice(&usage).unwrap_or_default();
        assert!(said.contains("Summarise the conversation"));
    }
    usage.reply_reserve = 100_000;
    assert!(context_advice(&usage).is_some_and(|text| text.contains("reply limit")));
}

#[test]
fn messages_that_are_left_out_are_mentioned_at_every_level() {
    let mut usage = usage(86_000, UsageLevel::Plenty, TokenBasis::Reported);
    let first = super::plan::turn(2, Some(1));
    usage.reads_from = Some(first.id);
    let summary = context_usage(&usage, UsageFreshness::Current);
    assert_eq!(summary.text, "67% used, oldest messages left out");
    assert_eq!(summary.status, "space 67%, oldest messages left out");
    assert_eq!(summary.mark, Some("!"));
    assert_eq!(context_advice(&usage), Some(crate::context_left_out()));
    let view = super::plan::view(vec![super::plan::turn(1, None), first], Vec::new());
    let left_out = |view| {
        let details = context_details(&usage, view);
        let line = details.into_iter().find(|line| line.label == "Left out");
        line.map(|line| line.value)
    };
    assert_eq!(left_out(None).as_deref(), Some("The oldest messages"));
    assert_eq!(
        left_out(Some(&view)).as_deref(),
        Some("The oldest messages")
    );
}

#[test]
fn the_plain_bar_is_never_longer_than_asked() {
    assert_eq!(context_bar(41, 20), "[########------------]");
    assert_eq!(context_bar(0, 4), "[----]");
    assert_eq!(context_bar(250, 4), "[####]");
}
