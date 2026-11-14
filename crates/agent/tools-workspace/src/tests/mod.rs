use crate::prelude::*;

use agent::{FileChange, LineOp, ToolStatus};

use crate::{diff::file_diff, glob, report, run_command::simple_argv};

#[test]
fn error_macro_preserves_kind_and_message() {
    let error = tools_workspace_err!(InvalidArguments, "path is required");
    assert_eq!(error.kind(), ErrorKind::InvalidArguments);
    assert_eq!(error.to_string(), "path is required");
}

#[test]
fn model_facing_errors_become_outcomes_and_others_fail_the_call() {
    let outcome = report::finish(Err(tools_workspace_err!(Ambiguous, "twice"))).unwrap();
    assert_eq!(
        outcome.status(),
        &ToolStatus::Error {
            message: "twice".to_owned()
        }
    );
    let failed = report::finish(Err(tools_workspace_err!(Command, "spawn failed"))).unwrap_err();
    assert_eq!(failed.kind(), agent::ErrorKind::Process);
    let blobs = report::finish(Err(tools_workspace_err!(Blobs, "store failed"))).unwrap_err();
    assert_eq!(blobs.kind(), agent::ErrorKind::Blobs);
}

#[test]
fn glob_matches_segments_spans_and_bare_names() {
    assert!(glob::matches("*.rs", "src/deep/a.rs"));
    assert!(!glob::matches("*.rs", "src/a.rsx"));
    assert!(glob::matches("src/*.rs", "src/a.rs"));
    assert!(!glob::matches("src/*.rs", "src/deep/a.rs"));
    assert!(glob::matches("src/**/a.rs", "src/a.rs"));
    assert!(glob::matches("src/**/a.rs", "src/x/y/a.rs"));
    assert!(glob::matches("a?c", "dir/abc"));
    assert!(!glob::matches("src/?", "src/ab"));
}

#[test]
fn simple_argv_splits_only_plain_lines() {
    assert_eq!(
        simple_argv("  git   status --short "),
        Some(vec!["git".into(), "status".into(), "--short".into()])
    );
    assert_eq!(
        simple_argv("echo a=b"),
        Some(vec!["echo".into(), "a=b".into()])
    );
    for line in [
        "A=1 ls",
        "ls\nrm x",
        "echo \"x\"",
        "ls *",
        "echo \\x",
        "(ls)",
        "   ",
    ] {
        assert_eq!(simple_argv(line), None, "{line:?}");
    }
}

#[test]
fn diff_has_one_hunk_with_context_and_line_numbers() {
    let old = "a\nb\nc\nd\ne\nf\ng\nh\n";
    let new = "a\nb\nc\nd\nE\nf\ng\nh\n";
    let diff = file_diff("x".to_owned(), FileChange::Modified, old, new);
    let hunk = diff
        .files
        .first()
        .expect("file")
        .hunks
        .first()
        .expect("hunk");
    assert_eq!(
        (hunk.old_start, hunk.old_len, hunk.new_start, hunk.new_len),
        (2, 7, 2, 7)
    );
    let ops: Vec<LineOp> = hunk.lines.iter().map(|line| line.op).collect();
    assert_eq!(ops.iter().filter(|op| **op == LineOp::Context).count(), 6);
    assert!(
        hunk.lines
            .iter()
            .any(|l| l.op == LineOp::Insert && l.text == "E")
    );
}

#[test]
fn diff_of_a_new_file_inserts_every_line() {
    let diff = file_diff("n".to_owned(), FileChange::Added, "", "x\r\ny\n");
    let hunk = diff
        .files
        .first()
        .expect("file")
        .hunks
        .first()
        .expect("hunk");
    assert_eq!((hunk.old_start, hunk.old_len, hunk.new_len), (1, 0, 2));
    let texts: Vec<&str> = hunk.lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts, ["x", "y"]);
}

#[test]
fn identical_texts_have_no_hunks() {
    let diff = file_diff("x".to_owned(), FileChange::Modified, "a\n", "a\n");
    assert!(diff.files.first().expect("file").hunks.is_empty());
}
