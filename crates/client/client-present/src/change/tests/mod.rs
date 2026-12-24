//! Reading stored diffs back, and the words for each kind of change.
use crate::prelude::*;

use client_state::re_exports::BlobDigest;
use client_state::view::{BlobRefView, DiffFileView, DiffSummaryView, FileChange};

use super::ChangeMark::{Added, Gap, Removed, Same};
use super::*;

fn summary(change: FileChange, insertions: u32, deletions: u32) -> DiffSummaryView {
    DiffSummaryView {
        blob: BlobRefView {
            digest: BlobDigest::of(b""),
            size: 0,
            media_type: "text/plain".into(),
        },
        files: vec![DiffFileView {
            path: "a.txt".into(),
            change,
            insertions,
            deletions,
        }],
        files_total: 1,
        insertions,
        deletions,
    }
}

const HEAD: &str = "--- a/a.txt\n+++ b/a.txt\n";

fn read(body: &str, (added, removed): (u32, u32)) -> Option<ProposedChange> {
    let summary = summary(FileChange::Modified, added, removed);
    ProposedChange::read(&format!("{HEAD}{body}"), &summary, usize::MAX)
}

#[test]
fn hunks_keep_their_line_numbers_and_a_gap_between_them() {
    let body = "@@ -3,3 +3,3 @@\n a\n-b\n+B\n c\n@@ -20,1 +20,2 @@\n x\n+-- y\n";
    let change = read(body, (2, 1)).unwrap();
    assert_eq!(change.path(), "a.txt");
    assert_eq!(change.headline(), "Adds 2 lines, removes 1");
    let lines: Vec<_> = change
        .lines()
        .iter()
        .map(|line| (line.mark, line.number, line.text.as_str()))
        .collect();
    assert_eq!(
        lines,
        [
            (Same, 3, "a"),
            (Removed, 4, "b"),
            (Added, 4, "B"),
            (Same, 5, "c"),
            (Gap, 0, ""),
            (Same, 20, "x"),
            (Added, 21, "-- y"),
        ]
    );
    assert_eq!((change.hidden(), change.shortened()), (0, false));
    assert_eq!(change_cut(&change), None);
}

#[test]
fn lines_that_look_like_headers_stay_text() {
    let body = "@@ -1,1 +1,1 @@\n--- a/b\n+++ b/c\n";
    let change = read(body, (1, 1)).unwrap();
    let texts: Vec<_> = change.lines().iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts, ["-- a/b", "++ b/c"]);
}

#[test]
fn new_emptied_same_and_line_break_changes_say_so() {
    let new = summary(FileChange::Added, 2, 0);
    let text = "--- /dev/null\n+++ b/a.txt\n@@ -1,0 +1,2 @@\n+x\n+\n";
    let change = ProposedChange::read(text, &new, usize::MAX).unwrap();
    assert_eq!(change.headline(), "New file with 2 lines");

    let new = summary(FileChange::Added, 0, 0);
    let text = "--- /dev/null\n+++ b/a.txt\n";
    let change = ProposedChange::read(text, &new, usize::MAX).unwrap();
    assert_eq!(change.headline(), "New empty file");
    assert!(change.lines().is_empty());

    for (body, counts, headline) in [
        (
            "@@ -1,2 +1,0 @@\n-x\n-y\n",
            (0, 2),
            "Removes all 2 lines and leaves the file empty",
        ),
        (
            "@@ -1,1 +1,0 @@\n-x\n",
            (0, 1),
            "Removes the only line and leaves the file empty",
        ),
        ("@@ -1,2 +1,1 @@\n x\n-y\n", (0, 1), "Removes 1 line"),
        ("@@ -1,1 +1,2 @@\n x\n+y\n", (1, 0), "Adds 1 line"),
        ("", (0, 0), "The file already has this text"),
        (
            "@@ -1,2 +1,2 @@\n-x\n-y\n+x\n+y\n",
            (2, 2),
            "Changes only line breaks",
        ),
        // A moved line has the same text, but in another place.
        (
            "@@ -1,2 +1,2 @@\n-x\n y\n+x\n",
            (1, 1),
            "Adds 1 line, removes 1",
        ),
    ] {
        assert_eq!(read(body, counts).unwrap().headline(), headline);
    }
}

#[test]
fn text_that_is_not_the_summarised_diff_is_refused() {
    for (body, counts) in [
        ("@@ -1,1 +1,1 @@\n-x\n+y\n", (2, 1)),
        ("@@ -1,1 +1,1 @@\n-x\n", (0, 1)),
        ("@@ -1,1 +1,1 @@\n-x\n?y\n", (1, 1)),
        ("@@ -1,1 +1,1 @@\n-x\n-y\n+z\n", (1, 2)),
        ("@@ -1,0 +1,0 @@\n", (0, 0)),
        ("@@ nonsense @@\n", (0, 0)),
        ("@@ -1,1 +1,1 @@\n\n+y\n", (1, 0)),
        ("@@ -1,0 +1,1 @@\n+y\n--- a/b\n+++ b/b\n", (1, 0)),
    ] {
        assert!(read(body, counts).is_none(), "{body:?}");
    }
    let summary = summary(FileChange::Modified, 0, 0);
    for text in ["", "--- a/a.txt\n", "+++ b/a.txt\n--- a/a.txt\n"] {
        assert!(
            ProposedChange::read(text, &summary, 9).is_none(),
            "{text:?}"
        );
    }
}

#[test]
fn a_very_large_change_keeps_its_start_and_counts_the_rest() {
    let body: String = (0..5_000).map(|n| format!("+line {n}\n")).collect();
    let text = format!("{HEAD}@@ -1,0 +1,5000 @@\n{body}");
    let summary = summary(FileChange::Modified, 5_000, 0);
    let change = ProposedChange::read(&text, &summary, 400).unwrap();
    assert_eq!((change.lines().len(), change.hidden()), (400, 4_600));
    assert_eq!(change.headline(), "Adds 5000 lines");
    assert_eq!(
        change_cut(&change).as_deref(),
        Some("Showing the first 400 lines")
    );
}

#[test]
fn a_very_long_line_says_how_much_was_left_out() {
    let long = "é".repeat(MAX_LINE_CHARS + 30);
    let change = read(&format!("@@ -1,0 +1,1 @@\n+{long}\n"), (1, 0)).unwrap();
    let text = &change.lines().first().unwrap().text;
    assert!(text.ends_with("é… 30 characters more"), "{text}");
    assert_eq!(change_cut(&change).as_deref(), Some("Long lines are cut"));
}

#[test]
fn only_a_write_without_a_diff_says_why() {
    let diff = summary(FileChange::Modified, 1, 0);
    assert_eq!(change_missing("write", Some(&diff)), None);
    assert_eq!(change_missing("edit", None), None);
    let why = change_missing("write", None).unwrap();
    assert_eq!(
        new_text_instead(why, false),
        "The change is too large to compare. This is the new text."
    );
    assert_eq!(
        new_text_instead(change_unreadable(), true),
        "The change could not be read. It leaves the file empty."
    );
    assert_eq!(change_path(&diff), "a.txt");
}
