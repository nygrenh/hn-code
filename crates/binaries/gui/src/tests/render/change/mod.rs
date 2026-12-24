//! Approval cards of writes: the diff, its loading and its fallbacks, and a script's file counts.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{ApprovalId, ChildDigest, SessionId};
use client_state::view::{
    ApprovalView, ContentView, DiffSummaryView, Effects, FileChange, Q, ToolCallState,
    ToolCallView, ToolResultView, ToolStatus, TranscriptEntry,
};

use crate::app::{App, Appearance, Message};
use crate::approvals::{ApprovalMsg, ExactArgs};
use crate::conversation::keys::{RowId, RowKey};
use crate::live::prepare::Preparer;
use crate::persist::UiState;
use crate::tests::live::Recorder;
use crate::theme::Pal;

use super::harness::{Harness, software_renderer, write_png};

const WINDOW: (u16, u16) = (900, 700);
const NARROW: (u16, u16) = (380, 900);

/// Changes every tool call, then prepares them as the feed does.
fn change(app: &mut App, change: impl Fn(&mut ToolCallView)) {
    let mut model = (*app.model).clone();
    for view in model.transcripts.values_mut() {
        let view = Arc::make_mut(view);
        for turn in &mut view.turns {
            for entry in &mut Arc::make_mut(turn).entries {
                if let TranscriptEntry::Tool(call) = entry {
                    change(call);
                }
            }
        }
        view.index_approvals();
    }
    model.prepared = Preparer::default().prepare(&model);
    drop(app.update(Message::Snapshot(Arc::new(model))));
}

/// A connected shell whose waiting write of `content` proposes `diff`.
fn writing(content: &str, diff: Option<DiffSummaryView>) -> (App, (Q<SessionId>, ApprovalId)) {
    let model = crate::demo::model().unwrap();
    let mut app = App::new(model, UiState::default(), true, None);
    app.setup.finished = true;
    app.sink = Some(Arc::new(Recorder::default()));
    let args = format!(r#"{{"path":"notes/plan.md","content":"{content}"}}"#);
    change(&mut app, |call| {
        if let Some(approval) = &mut call.approval {
            approval.proposed_diff.clone_from(&diff);
            call.args = ContentView::Inline(args.clone());
        }
    });
    let session = app.active.unwrap();
    let view = app.model.transcript(session).unwrap();
    let approval = view.pending_approvals().next().unwrap().2.id;
    (app, (session, approval))
}

/// The same with the diff `text` read.
fn proposing(change: FileChange, text: &str, counts: (u32, u32)) -> App {
    let summary = crate::demo::stored("notes/plan.md", change, text, counts);
    let (mut app, key) = writing("x", Some(summary.clone()));
    app.approvals.show_sample(key, &summary, text);
    app
}

fn expand(app: &mut App) {
    let session = app.active.unwrap();
    let view = app.model.transcript(session).unwrap();
    let call = view.pending_approvals().next().unwrap().1.id;
    drop(app.update(Message::ToggleRow(RowKey {
        session,
        row: RowId::ToolMore(call),
    })));
}

/// Every text on screen in a light and a dark window; writes both when asked to.
fn texts(app: &mut App, name: &str, (width, height): (u16, u16)) -> Vec<String> {
    let mut texts = Vec::new();
    app.viewport = iced::Size::new(f32::from(width), f32::from(height));
    for dark in [false, true] {
        app.appearance = Appearance::new(app.appearance.settings(), dark);
        let mut harness = Harness::with_renderer(app.view(), width, height, software_renderer());
        let probe = harness.measure();
        texts = probe.text().map(str::to_owned).collect();
        let pixmap = harness.draw(Pal::new(dark), iced::mouse::Cursor::Unavailable);
        if let Some(directory) = std::env::var_os("HN_CODE_RENDER_PNG_DIR") {
            let theme = if dark { "dark" } else { "light" };
            let name = format!("change-{name}-{theme}");
            write_png(&pixmap, std::path::Path::new(&directory), &name);
        }
    }
    texts
}

#[track_caller]
fn expect(texts: &[String], wanted: &[&str]) {
    for wanted in wanted {
        assert!(
            texts.iter().any(|text| text.contains(wanted)),
            "missing {wanted}: {texts:#?}"
        );
    }
}

#[track_caller]
fn expect_none(texts: &[String], unwanted: &str) {
    assert!(
        !texts.iter().any(|text| text.contains(unwanted)),
        "found {unwanted}: {texts:#?}"
    );
}

const EDITED: &str = "--- a/notes/plan.md\n+++ b/notes/plan.md\n@@ -1,3 +1,3 @@\n # Plan\n-Old aim\n+New aim\n \n@@ -120,2 +120,3 @@\n Later\n+Then rest\n End\n";

#[test]
fn an_edited_file_shows_only_what_changes_with_its_line_numbers() {
    let mut app = proposing(FileChange::Modified, EDITED, (2, 1));
    for (name, window) in [("edited", WINDOW), ("edited-narrow", NARROW)] {
        let seen = texts(&mut app, name, window);
        expect(
            &seen,
            &[
                "Let hn-code write this file?",
                "notes/plan.md",
                "Adds 2 lines, removes 1",
                "  2 − ",
                "Old aim",
                "  2 + ",
                "New aim",
                "121 + ",
                "Then rest",
                "⋯",
                "Allow once",
                "Don't allow",
            ],
        );
        expect_none(&seen, "This is the new text");
    }
}

#[test]
fn a_new_file_and_an_emptied_one_say_so() {
    let new = "--- /dev/null\n+++ b/notes/plan.md\n@@ -1,0 +1,2 @@\n+# Plan\n+First step\n";
    let seen = texts(
        &mut proposing(FileChange::Added, new, (2, 0)),
        "new",
        WINDOW,
    );
    expect(&seen, &["New file with 2 lines", "# Plan", "First step"]);

    let blank = "--- /dev/null\n+++ b/notes/plan.md\n";
    let seen = texts(
        &mut proposing(FileChange::Added, blank, (0, 0)),
        "new-empty",
        WINDOW,
    );
    expect(&seen, &["New empty file", "Allow once"]);

    let emptied = "--- a/notes/plan.md\n+++ b/notes/plan.md\n@@ -1,2 +1,0 @@\n-# Plan\n-Aim\n";
    let seen = texts(
        &mut proposing(FileChange::Modified, emptied, (0, 2)),
        "emptied",
        WINDOW,
    );
    expect(
        &seen,
        &["Removes all 2 lines and leaves the file empty", "Aim"],
    );

    let same = "--- a/notes/plan.md\n+++ b/notes/plan.md\n";
    let mut app = proposing(FileChange::Modified, same, (0, 0));
    expect(
        &texts(&mut app, "same", WINDOW),
        &["The file already has this text"],
    );
}

#[test]
fn a_diff_on_its_way_keeps_its_counts_and_only_refusing_works() {
    let summary = crate::demo::stored("notes/plan.md", FileChange::Modified, EDITED, (2, 1));
    let (mut app, _) = writing("New aim", Some(summary));
    let seen = texts(&mut app, "reading", WINDOW);
    expect(
        &seen,
        &[
            "notes/plan.md",
            "Adds 2 lines, removes 1",
            "Reading the change…",
            "Don't allow",
        ],
    );
    expect_none(&seen, "New aim");
}

#[test]
fn a_write_without_a_diff_shows_the_new_text_and_why() {
    let (mut app, _) = writing("First line\\nSecond line", None);
    let seen = texts(&mut app, "too-large", WINDOW);
    expect(
        &seen,
        &[
            "The change is too large to compare. This is the new text.",
            "First line",
            "Second line",
            "Allow once",
        ],
    );
    let (mut app, _) = writing("", None);
    expect(
        &texts(&mut app, "too-large-empty", WINDOW),
        &["The change is too large to compare. It leaves the file empty."],
    );
}

#[test]
fn an_unreadable_diff_shows_the_new_text_and_offers_another_try() {
    let broken = "not a diff";
    let summary = crate::demo::stored("notes/plan.md", FileChange::Modified, broken, (2, 1));
    let (mut app, key) = writing("First line", Some(summary));
    app.approvals.fail_sample(key);
    let seen = texts(&mut app, "unreadable", WINDOW);
    expect(
        &seen,
        &[
            "The change could not be read. This is the new text.",
            "Try again",
            "First line",
        ],
    );
    texts(&mut app, "unreadable-narrow", NARROW);
}

#[test]
fn a_mere_preview_is_never_called_the_new_text() {
    let summary = crate::demo::stored("notes/plan.md", FileChange::Modified, "x", (2, 1));
    for (name, diff, why) in [
        ("preview", None, "The change is too large to compare"),
        (
            "preview-unreadable",
            Some(summary),
            "The change could not be read",
        ),
    ] {
        let (mut app, key) = writing("x", diff);
        change(&mut app, |call| {
            if let Some(approval) = &mut call.approval {
                let blob = client_state::view::BlobRefView {
                    digest: approval.args_digest,
                    size: 2_000_000,
                    media_type: "application/json".into(),
                };
                approval.args = Some(blob.clone());
                call.args = ContentView::Blob {
                    blob,
                    preview: "{\"path\":\"notes".into(),
                };
            }
        });
        app.approvals.fail_sample(key);
        let seen = texts(&mut app, name, WINDOW);
        expect(&seen, &[why, client_present::incomplete_args()]);
        expect_none(&seen, "This is the new text");
        let tries = seen.iter().filter(|text| *text == "Try again").count();
        assert_eq!(tries, 1, "one way to try again: {seen:#?}");
    }
}

#[test]
fn an_edit_card_says_nothing_about_a_missing_diff() {
    let (mut app, _) = writing("x", None);
    change(&mut app, |call| {
        if call.approval.is_some() {
            call.tool = "edit".into();
            call.args = ContentView::Inline(r#"{"path":"a","old":"b","new":"c"}"#.into());
        }
    });
    let seen = texts(&mut app, "edit", WINDOW);
    expect(&seen, &["Let hn-code edit this file?"]);
    expect_none(&seen, "too large");
}

#[test]
fn long_lines_wrap_and_a_large_change_opens_to_a_bounded_part() {
    let long = "word ".repeat(300);
    let body: String = (1..3_000).map(|n| format!("+line {n}\n")).collect();
    let text = format!(
        "--- a/notes/plan.md\n+++ b/notes/plan.md\n@@ -1,0 +1,3000 @@\n+{long}the end\n{body}"
    );
    let mut app = proposing(FileChange::Modified, &text, (3_000, 0));
    for (name, window) in [("large", WINDOW), ("large-narrow", NARROW)] {
        let seen = texts(&mut app, name, window);
        expect(
            &seen,
            &["Adds 3000 lines", "word word", "Show 388 more lines"],
        );
        expect_none(&seen, "the end");
    }
    expand(&mut app);
    let seen = texts(&mut app, "large-open", (900, 1200));
    expect(
        &seen,
        &[
            "the end",
            "line 399",
            "Showing the first 400 lines",
            "Copy all",
        ],
    );
    expect_none(&seen, "line 400");
}

#[test]
fn a_change_of_one_long_line_offers_its_end() {
    let long = "a".repeat(700);
    let text =
        format!("--- a/notes/plan.md\n+++ b/notes/plan.md\n@@ -1,0 +1,1 @@\n+{long}the end\n");
    let mut app = proposing(FileChange::Modified, &text, (1, 0));
    let seen = texts(&mut app, "long-line", NARROW);
    expect(&seen, &["Show long lines in full"]);
    expect_none(&seen, "the end");
    expand(&mut app);
    let seen = texts(&mut app, "long-line-open", NARROW);
    expect(&seen, &["the end"]);
    expect_none(&seen, "Show long lines");
}

#[test]
fn a_finished_script_says_what_it_did_with_files() {
    let (mut app, _) = writing("x", None);
    let finish = |app: &mut App, counts: (u64, u64, u64)| {
        change(app, |call| {
            if call.approval.is_none() && call.tool != "run_script" {
                return;
            }
            let mut digest = ChildDigest::default();
            digest.files.files_read = counts.0;
            digest.files.listings = counts.1;
            digest.files.scratch_writes = counts.2;
            call.tool = "run_script".into();
            call.approval = None;
            call.args = ContentView::Inline(r##"{"code":"# Count the notes\nprint(3)"}"##.into());
            call.state = ToolCallState::Completed(Box::new(ToolResultView {
                status: ToolStatus::Ok,
                exit_code: None,
                summary: "3".into(),
                output: None,
                output_preview: "3".into(),
                truncated: false,
                diff: None,
                duration_ms: Some(900),
                partial_effects: Effects::None,
                at: call.requested_at,
                child_digest: Some(digest),
                capture: None,
                store_manifest: None,
            }));
        });
    };
    finish(&mut app, (41, 3, 2));
    let session = app.active.unwrap();
    let script = {
        let view = app.model.transcript(session).unwrap();
        let mut calls = view.turns.iter().flat_map(|turn| turn.tool_calls());
        calls.find(|call| call.tool == "run_script").unwrap().id
    };
    expect_none(&texts(&mut app, "script-closed", WINDOW), "Read 41 files");
    drop(app.update(Message::ToggleRow(RowKey {
        session,
        row: RowId::Tool(script),
    })));
    expect(
        &texts(&mut app, "script-files", WINDOW),
        &["Read 41 files, listed 3 folders, made 2 changes in the scratch folder"],
    );
    finish(&mut app, (0, 0, 0));
    expect_none(&texts(&mut app, "script-no-files", WINDOW), "scratch");
}
