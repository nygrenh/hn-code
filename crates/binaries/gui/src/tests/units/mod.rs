//! Token, price and usage formatting.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{CostView, PriceView, UsageView};

use crate::conversation::ending::{served_instead, usage_line};
use crate::profiles::{parse_per_mtok, per_mtok_text};
use crate::units::{per_mtok, tokens};

#[test]
fn token_counts_are_short() {
    for (n, text) in [
        (0, "0"),
        (950, "950"),
        (1_000, "1k"),
        (12_340, "12.3k"),
        (99_949, "99.9k"),
        (123_456, "123k"),
        (999_499, "999k"),
        (999_500, "1M"),
        (1_250_000, "1.3M"),
        (u64::MAX, "18446744073710M"),
    ] {
        assert_eq!(tokens(n), text, "{n}");
    }
}

#[test]
fn catalogue_prices_show_per_million_tokens() {
    assert_eq!(per_mtok(PriceView::Free), "free");
    assert_eq!(per_mtok(PriceView::Dynamic), "dynamic");
    assert_eq!(per_mtok(PriceView::Unknown(9)), "unknown");
    // $3 per million is 3 µUSD = 3_000_000 pico per token.
    assert_eq!(
        per_mtok(PriceView::Fixed(CostView::from_pico(3_000_000))),
        "$3.00"
    );
}

#[test]
fn price_caps_parse_as_dollars_per_million_tokens() {
    for (text, pico) in [
        ("3", Some(3_000_000)),
        ("$15.5", Some(15_500_000)),
        (" .25 ", Some(250_000)),
        ("0", Some(0)),
        ("0.000001", Some(1)),
        ("0.0000001", None),
        ("-1", None),
        ("1e3", None),
        ("", None),
        (".", None),
        ("1.2.3", None),
        ("99999999999999999999", None),
    ] {
        assert_eq!(parse_per_mtok(text).map(CostView::pico), pico, "{text:?}");
    }
    for pico in [0, 1, 250_000, 3_000_000, 15_500_000, 123_456_789] {
        let cost = CostView::from_pico(pico);
        assert_eq!(parse_per_mtok(&per_mtok_text(cost)), Some(cost), "{pico}");
    }
    assert_eq!(per_mtok_text(CostView::from_pico(15_500_000)), "15.5");
}

#[test]
fn usage_lines_leave_out_what_was_not_reported() {
    assert_eq!(usage_line(&UsageView::default()), None);
    let usage = UsageView {
        input: 12_340,
        output: 1_120,
        reasoning: 800,
        cost: Some(CostView::from_pico(4_200_000_000)),
        ..UsageView::default()
    };
    assert_eq!(
        usage_line(&usage).as_deref(),
        Some("in 12.3k · out 1.1k · reason 800 · $0.0042")
    );
    // An unknown cost is not shown as free.
    let unbilled = UsageView {
        input: 5,
        ..UsageView::default()
    };
    assert_eq!(usage_line(&unbilled).as_deref(), Some("in 5"));
}

#[test]
fn the_demo_turn_shows_the_model_that_served_it() {
    let model = crate::demo::model().unwrap();
    let session = model.newest().unwrap();
    let view = model.transcript(session).unwrap();
    let first = view.active_turns().next().unwrap();
    assert_eq!(served_instead(first), Some("claude-fallback"));
    let mut same = first.clone();
    same.model = "claude-fallback".into();
    assert_eq!(served_instead(&same), None);
}
