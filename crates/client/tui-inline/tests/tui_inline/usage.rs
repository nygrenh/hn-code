//! The usage line under a finished turn: tokens, cost and the served model.
use client_state::view::{CostView, RoundView, TurnOutcome, UsageView};
use hn_code_tui_inline::{Committer, RowStyle, WrapWidth};

use crate::common::{done, turn, user, view};

fn printed(usage: UsageView, rounds: Vec<RoundView>) -> Vec<(String, RowStyle)> {
    let mut finished = turn(
        1,
        vec![user(1, "hello"), done(2, "world")],
        Some(TurnOutcome::Completed),
    );
    finished.usage = usage;
    finished.rounds = rounds;
    let mut committer = Committer::new();
    committer
        .advance(
            Some(&view(1, vec![finished])),
            WrapWidth::Unbounded,
            usize::MAX,
        )
        .history()
        .iter()
        .map(|row| (row.text().to_owned(), row.style()))
        .collect()
}

fn round(served: &str) -> RoundView {
    RoundView {
        round: 1,
        usage: UsageView::default(),
        served_model: Some(served.to_owned()),
        served_provider: None,
        intent_count: 0,
        admission: None,
    }
}

#[test]
fn finished_turn_prints_one_dim_usage_line_with_cost() {
    let usage = UsageView {
        input: 12_345,
        output: 1_100,
        reasoning: 800,
        cost: Some(CostView::from_pico(4_200_000_000)),
        ..UsageView::default()
    };
    let rows = printed(usage, Vec::new());
    let footer = rows
        .iter()
        .position(|(text, _)| text == "─ completed")
        .unwrap();
    assert_eq!(
        rows[footer + 1],
        (
            String::from("in 12.3k · out 1.1k · reason 800 · $0.0042"),
            RowStyle::Dim
        )
    );
}

#[test]
fn usage_line_names_a_served_model_that_differs_and_large_counts() {
    let usage = UsageView {
        input: 2_500_000,
        output: 999,
        cache_read: 999_960,
        ..UsageView::default()
    };
    let rows = printed(usage, vec![round("test"), round("other/model")]);
    assert!(
        rows.iter()
            .any(|(text, _)| text == "in 2.5M · out 999 · cache 1.0M · via other/model"),
        "{rows:#?}"
    );
    // The requested model (`test`) serving the turn is not called out.
    let same = printed(
        UsageView {
            input: 1,
            ..UsageView::default()
        },
        vec![round("test")],
    );
    assert!(
        same.iter().any(|(text, _)| text == "in 1 · out 0"),
        "{same:#?}"
    );
}

#[test]
fn turn_without_usage_prints_no_usage_line() {
    let rows = printed(UsageView::default(), Vec::new());
    let footer = rows
        .iter()
        .position(|(text, _)| text == "─ completed")
        .unwrap();
    assert_eq!(rows[footer + 1].0, "");
    assert_eq!(rows.len(), footer + 2);
}
