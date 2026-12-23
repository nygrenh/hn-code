#![allow(clippy::unwrap_used, reason = "test assertions and fixtures")]
use crate::prelude::*;

use agent::{
    FieldValue, ScriptResult, SubCallOutcome, SubCallStatus, Truncation, re_exports::ToolCallId,
};

use super::{Cut, Cuts};

fn outcome(truncation: Truncation, field: Option<(&str, FieldValue)>) -> SubCallOutcome {
    let result = ScriptResult::new(truncation);
    let result = match field {
        Some((name, value)) => result.with_field(name, value).unwrap(),
        None => result,
    };
    let id = ToolCallId::from_bytes([1; 16]);
    SubCallOutcome::new(id, SubCallStatus::Ok, Some(result), None, "")
}

fn line(cuts: impl IntoIterator<Item = Option<Cut>>) -> Option<String> {
    let mut all = Cuts::default();
    cuts.into_iter().flatten().for_each(|cut| all.add(cut));
    all.line()
}

#[test]
fn every_cut_names_its_reason_and_a_whole_result_says_nothing() {
    use Truncation::{Complete, Truncated};
    let text = |text: &str| FieldValue::Text(text.to_owned());
    for (truncation, field, body_cut, expected) in [
        (Complete, None, false, None),
        (
            Complete,
            Some(("next_offset", FieldValue::Int(9))),
            false,
            None,
        ),
        (
            Truncated,
            Some(("reason", text("walk_limit"))),
            false,
            Some("walk_limit"),
        ),
        (
            Truncated,
            Some(("capture_loss", text("capture_limit"))),
            true,
            Some("capture_limit"),
        ),
        (Complete, None, true, Some("over 8 MiB")),
        (
            Truncated,
            Some(("next_offset", FieldValue::Int(9))),
            false,
            Some("read_limit"),
        ),
        (
            Truncated,
            Some(("reason", FieldValue::Null)),
            false,
            Some("unknown limit"),
        ),
    ] {
        let cut = Cut::of("look", &outcome(truncation, field), body_cut);
        let expected =
            expected.map(|why| format!("truncated results, data is missing: look ({why})"));
        assert_eq!(line([cut]), expected);
    }
}

#[test]
fn a_call_without_a_result_is_not_a_cut() {
    let id = ToolCallId::from_bytes([1; 16]);
    let failed = SubCallOutcome::new(id, SubCallStatus::Error, None, None, "no");
    assert_eq!(Cut::of("look", &failed, false), None);
}

#[test]
fn the_line_groups_calls_and_stays_one_bounded_line() {
    let long = "é\n".repeat(200);
    let cuts = (0..9).flat_map(|n| {
        let field = ("reason", FieldValue::Text(long.clone()));
        let outcome = outcome(Truncation::Truncated, Some(field));
        let tool = format!("{n}{}", "t".repeat(63));
        [(); 2].map(|()| Cut::of(&tool, &outcome, false))
    });
    let line = line(cuts).unwrap();
    assert!(line.contains(": 2x 0ttt"), "{line}");
    assert!(line.ends_with(", 10 more"), "{line}");
    assert_eq!(line.lines().count(), 1);
    assert!(line.len() < 600, "{}", line.len());
}
