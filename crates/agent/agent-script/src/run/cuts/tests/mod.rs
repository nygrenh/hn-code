#![allow(clippy::unwrap_used, reason = "test assertions and fixtures")]
use crate::prelude::*;

use agent::{ScriptResult, SubCallOutcome, SubCallStatus, Truncation, re_exports::ToolCallId};

use super::{Cut, Cuts};
use crate::value::Body;

fn outcome(truncation: Truncation, reason: Option<&str>) -> SubCallOutcome {
    let result = ScriptResult::new(truncation);
    let result = match reason {
        Some(reason) => result.with_reason(reason).unwrap(),
        None => result,
    };
    let id = ToolCallId::from_bytes([1; 16]);
    SubCallOutcome::new(id, SubCallStatus::Ok, Some(result), None, "")
}

fn body(cut: bool) -> Body {
    Body {
        cut,
        ..Body::default()
    }
}

fn line(cuts: impl IntoIterator<Item = Option<Cut>>) -> Option<String> {
    let mut all = Cuts::default();
    cuts.into_iter().flatten().for_each(|cut| all.add(cut));
    all.line()
}

#[test]
fn every_cut_names_its_reason_and_a_whole_result_says_nothing() {
    use Truncation::{Complete, Truncated};
    for (truncation, reason, body_cut, expected) in [
        (Complete, None, false, None),
        // Something else than missing data.
        (Complete, Some("invalid_utf8"), false, None),
        (Truncated, Some("walk_limit"), false, Some("walk_limit")),
        (
            Truncated,
            Some("capture_limit"),
            true,
            Some("capture_limit"),
        ),
        (Complete, Some("invalid_utf8"), true, Some("text_limit")),
        (Truncated, None, false, Some("unknown_limit")),
    ] {
        let cut = Cut::of("look", &outcome(truncation, reason), &body(body_cut));
        let expected =
            expected.map(|why| format!("truncated results, data is missing: look ({why})"));
        assert_eq!(line([cut]), expected);
    }
}

#[test]
fn a_call_without_a_result_is_not_a_cut() {
    let id = ToolCallId::from_bytes([1; 16]);
    let failed = SubCallOutcome::new(id, SubCallStatus::Error, None, None, "no");
    assert_eq!(Cut::of("look", &failed, &body(false)), None);
}

#[test]
fn the_line_groups_calls_and_stays_one_bounded_line() {
    let long = "é".repeat(agent::MAX_RESULT_REASON_BYTES / 2);
    let cuts = (0..9).flat_map(|n| {
        let outcome = outcome(Truncation::Truncated, Some(&long));
        let tool = format!("{n}{}", "t".repeat(63));
        [(); 2].map(|()| Cut::of(&tool, &outcome, &body(false)))
    });
    let line = line(cuts).unwrap();
    assert!(line.contains(": 2x 0ttt"), "{line}");
    assert!(line.ends_with(", 10 more"), "{line}");
    assert_eq!(line.lines().count(), 1);
    assert!(line.len() < 600, "{}", line.len());
}
