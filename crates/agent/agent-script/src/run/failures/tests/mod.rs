#![allow(clippy::unwrap_used, reason = "test assertions and fixtures")]
use crate::prelude::*;

use super::{Failure, Failures, subject};
use crate::effects::{CallKind, Intent};

fn read(path: &str) -> Failure {
    Failure::new(
        "read_file",
        path,
        "read_file failed: workspace path does not exist",
    )
}

#[test]
fn handled_failures_are_named_up_to_four() {
    let mut failures = Failures::default();
    assert_eq!(Failures::default().line(None), None);
    failures.add(read("gone.rs"));
    failures.answered();
    failures.add(Failure::new("look", "", "look did not run: busy\nnow"));
    assert_eq!(
        failures.line(None).unwrap(),
        "2 calls failed and the script went on: read_file gone.rs (workspace path does not \
         exist); look (look did not run: busy now)"
    );
    let mut many = Failures::default();
    (0..6).for_each(|n| many.add(read(&format!("{n}.rs"))));
    let line = many.line(None).unwrap();
    assert!(line.starts_with("6 calls failed"), "{line}");
    assert!(line.contains("3.rs") && !line.contains("4.rs"), "{line}");
    assert!(line.ends_with("; 2 more"), "{line}");
}

#[test]
fn the_failure_that_ended_the_script_is_not_called_handled() {
    let ended = "RuntimeError: read_file failed: workspace path does not exist";
    let mut failures = Failures::default();
    failures.add(read("a.rs"));
    failures.answered();
    failures.add(read("b.rs"));
    let line = failures.line(Some(ended)).unwrap();
    assert!(
        line.starts_with("1 call failed") && line.contains("a.rs"),
        "{line}"
    );

    let mut other = Failures::default();
    other.add(read("a.rs"));
    let line = other.line(Some("KeyError: 'x'")).unwrap();
    assert!(line.contains("a.rs"), "{line}");
}

#[test]
fn a_subject_is_one_bounded_line_of_the_arguments() {
    let intent = |args: &str| Intent {
        call_id: 1,
        name: "x".to_owned(),
        args: args.to_owned(),
        site: CallSite::Awaited,
        range: SourceRange { start: 0, end: 1 },
        kind: CallKind::Read,
    };
    let of = |args: &str| subject(&intent(args));
    assert_eq!(of(r#"{"path":"src","pattern":"a\nb"}"#), "a b");
    assert_eq!(of(r#"{"path":"a.rs","old":"x"}"#), "a.rs");
    assert_eq!(of(r#"{"path":3}"#), "");
    assert_eq!(of("[]"), "");
    let long = of(&format!(r#"{{"command":"{}"}}"#, "é".repeat(400)));
    assert!(long.len() < 110 && long.ends_with("..."), "{long}");
}
