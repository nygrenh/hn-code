#![allow(clippy::unwrap_used, reason = "test assertions and fixtures")]
use crate::prelude::*;

use super::{Stop, framed, is_misread};

#[test]
fn only_errors_about_data_and_empty_output_ask_for_a_form() {
    let raised = |text: &str| Stop::Raised(text.to_owned());
    for (stop, printed, expected) in [
        (raised("script.py:2:7: KeyError: minutes"), "some", true),
        (raised("script.py:2:7: IndexError: x"), "", true),
        (raised("script.py:2:7: ValueError (no message)"), "", true),
        (
            raised("script.py:2:7: json.JSONDecodeError: Expecting value"),
            "",
            true,
        ),
        (raised("KeyError: a"), "", true),
        (
            raised("script.py:2:7: RuntimeError: KeyError: a"),
            "",
            false,
        ),
        (raised("script.py:2:7: error[x]: ValueError: y"), "", false),
        (raised("script.py:2:7: MemoryError: ValueError"), "", false),
        (Stop::Complete, "", true),
        (Stop::Complete, " []\n\n{}\n", true),
        (Stop::Complete, "0\n", false),
        (Stop::Complete, "None\n", false),
        (Stop::Complete, "[]\nfound", false),
        (Stop::Cancelled, "", false),
        (Stop::Refused("KeyError: a".to_owned()), "", false),
        (Stop::OutOfTime(String::new()), "", false),
        (Stop::ChildTimedOut(String::new()), "", false),
        (Stop::Failed(String::new()), "", false),
        (Stop::Lost, "", false),
        (Stop::Stalled, "", false),
    ] {
        assert_eq!(
            is_misread(&stop, Some(printed)),
            expected,
            "{stop:?} {printed:?}"
        );
    }
    assert!(
        !is_misread(&Stop::Complete, None),
        "more was printed than kept"
    );
}

#[test]
fn every_line_of_a_form_is_marked() {
    let text = framed("output", "one\n[kept: x]\n");
    let marked: Vec<&str> = text.lines().skip(1).collect();
    assert_eq!(marked, ["  | one", "  | [kept: x]"]);
}
