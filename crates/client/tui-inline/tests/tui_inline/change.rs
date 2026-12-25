//! The diff of a waiting write in the approval prompt, and a script's file counts.
use std::sync::Arc;

use client_present::ProposedChange;
use client_state::re_exports::ChildDigest;
use client_state::view::{ApprovalView, FileChange, ToolCallState, TurnOutcome};
use hn_code_tui_inline::{
    ApprovalPrompt, ApprovalRequest, ArgsState, ChangeState, ComposerKey, InlineTerminal,
    PromptAction, PromptKey, ScriptOrigin,
};

use crate::common::{Vt, approval, completed_tool, diff, terminal, tool, turn, user, view};

const EDITED: &str = "--- a/notes/plan.md\n+++ b/notes/plan.md\n@@ -1,3 +1,3 @@\n # Plan\n-Old aim\n+New aim\n \n@@ -20,2 +20,3 @@\n Later\n+Then rest\n End\n";

/// A waiting write of `notes/plan.md` whose diff has these counts.
fn write(change: FileChange, (insertions, deletions): (u32, u32)) -> ApprovalView {
    let mut card = approval(1);
    card.tool = "write".to_owned();
    card.args_preview = r#"{"path":"notes/plan.md","content":"New aim"}"#.to_owned();
    let mut summary = diff();
    summary.files.truncate(1);
    summary.files[0].path = "notes/plan.md".to_owned();
    summary.files[0].change = change;
    summary.files[0].insertions = insertions;
    summary.files[0].deletions = deletions;
    summary.files_total = 1;
    summary.insertions = insertions;
    summary.deletions = deletions;
    card.proposed_diff = Some(summary);
    card
}

fn ready(card: &ApprovalView, text: &str) -> ApprovalRequest {
    let summary = card.proposed_diff.as_ref().unwrap();
    let change = ProposedChange::read(text, summary, 5_000).unwrap();
    ApprovalRequest::new(card).with_change(ChangeState::Ready(Arc::new(change)))
}

/// A new file of `lines` numbered lines.
fn long(lines: u32) -> ApprovalRequest {
    let body: String = (1..=lines).map(|n| format!("+row {n} end\n")).collect();
    let text = format!("--- /dev/null\n+++ b/notes/plan.md\n@@ -1,0 +1,{lines} @@\n{body}");
    ready(&write(FileChange::Added, (lines, 0)), &text)
}

fn shown(rows: u16, cols: u16, request: ApprovalRequest) -> (Vt, InlineTerminal<Vt>) {
    let vt = Vt::new(rows, cols);
    vt.feed(b"$ hn-code\r\n");
    let mut ui = terminal(&vt);
    ui.set_approval(Some(request));
    // Once to show it, once more after the wait.
    ui.draw(None).unwrap();
    ui.draw(None).unwrap();
    (vt, ui)
}

fn press(ui: &mut InlineTerminal<Vt>, key: ComposerKey) {
    let action = ui.prompt_key(PromptKey::Key(key));
    assert!(action == PromptAction::Edited, "{action:?}");
    ui.draw(None).unwrap();
}

#[track_caller]
fn expect(vt: &Vt, wanted: &[&str]) {
    let screen = vt.screen();
    for wanted in wanted {
        let found = screen.iter().any(|row| row.contains(wanted));
        assert!(found, "missing {wanted}: {screen:#?}");
    }
}

#[track_caller]
fn expect_none(vt: &Vt, unwanted: &str) {
    let screen = vt.screen();
    let found = screen.iter().any(|row| row.contains(unwanted));
    assert!(!found, "found {unwanted}: {screen:#?}");
}

#[test]
fn a_write_shows_its_diff_in_place_of_the_json() {
    let card = write(FileChange::Modified, (2, 1));
    let (vt, _ui) = shown(24, 80, ready(&card, EDITED));
    expect(
        &vt,
        &[
            "? allow write [",
            "]: notes/plan.md",
            "  Adds 2 lines, removes 1",
            "   2 − Old aim",
            "   2 + New aim",
            "   ⋯",
            "  21 + Then rest",
            "a approve",
        ],
    );
    expect_none(&vt, "content");
    expect_none(&vt, "to move");
}

#[test]
fn new_and_emptied_files_say_so() {
    let card = write(FileChange::Added, (0, 0));
    let (vt, _ui) = shown(16, 80, ready(&card, "--- /dev/null\n+++ b/notes/plan.md\n"));
    expect(&vt, &["  New empty file", "a approve"]);
    let card = write(FileChange::Modified, (0, 1));
    let text = "--- a/notes/plan.md\n+++ b/notes/plan.md\n@@ -1,1 +1,0 @@\n-Aim\n";
    let (vt, _ui) = shown(16, 80, ready(&card, text));
    expect(
        &vt,
        &[
            "Removes the only line and leaves the file empty",
            "  1 − Aim",
        ],
    );
}

#[test]
fn a_diff_on_its_way_an_unreadable_one_and_a_missing_one_differ() {
    let card = write(FileChange::Modified, (2, 1));
    let (vt, _ui) = shown(16, 80, ApprovalRequest::new(&card));
    expect(&vt, &["  Reading the change…", "  Adds 2 lines, removes 1"]);
    expect_none(&vt, "content");

    let request = ApprovalRequest::new(&card).with_change(ChangeState::Unreadable);
    let (vt, _ui) = shown(16, 80, request);
    expect(
        &vt,
        &[
            "The change could not be read. This is the new text.",
            "New aim",
        ],
    );

    let mut card = card;
    card.proposed_diff = None;
    let (vt, _ui) = shown(16, 80, ApprovalRequest::new(&card));
    expect(
        &vt,
        &[
            "The change is too large to compare. This is the new text.",
            "New aim",
        ],
    );
    card.args_preview = r#"{"path":"notes/plan.md","content":""}"#.to_owned();
    let (vt, _ui) = shown(16, 80, ApprovalRequest::new(&card));
    expect(&vt, &["It leaves the file empty."]);
    let request = ApprovalRequest::new(&card).with_args_state(ArgsState::Reading);
    let (vt, _ui) = shown(16, 80, request);
    expect(
        &vt,
        &["The change is too large to compare", "Incomplete preview"],
    );
    expect_none(&vt, "This is the new text");
    expect_none(&vt, "leaves the file empty");
}

#[test]
fn nobody_approves_a_change_that_is_still_being_read() {
    let card = write(FileChange::Modified, (2, 1));
    let request = || {
        ApprovalRequest::new(&card)
            .with_remember("write:write_workspace".to_owned())
            .with_queue(1, 2)
            .with_script(ScriptOrigin::new(None))
    };
    let key = |ch| PromptKey::Key(ComposerKey::Char(ch));
    let (vt, mut ui) = shown(16, 100, request());
    for ch in ['a', 'y', 'r', 'A'] {
        assert!(ui.prompt_key(key(ch)) == PromptAction::Edited, "{ch}");
        ui.draw(None).unwrap();
        assert!(!ui.prompt().unwrap().sent(), "{ch}");
    }
    expect(&vt, &["Reading the change…", "  d deny   Tab "]);
    expect_none(&vt, "approve");
    assert!(ui.prompt_key(key('\t')) == PromptAction::Next);
    for (ch, wanted) in [('d', PromptAction::Edited), ('x', PromptAction::DenyScript)] {
        let mut prompt = ApprovalPrompt::new(request());
        assert!(prompt.apply(key(ch)) == wanted, "{ch}");
        assert!(prompt.editing_reason() || prompt.sent(), "{ch}");
    }

    let summary = card.proposed_diff.as_ref().unwrap();
    let change = ProposedChange::read(EDITED, summary, 100).unwrap();
    for state in [
        ChangeState::Ready(Arc::new(change)),
        ChangeState::Unreadable,
    ] {
        ui.set_approval(Some(request().with_change(state)));
        ui.draw(None).unwrap();
        ui.draw(None).unwrap();
        expect(&vt, &["a approve   d deny   r approve and remember"]);
        expect_none(&vt, "Reading the change…");
        let mut prompt = ui.prompt().unwrap().clone();
        assert!(prompt.apply(key('r')) == PromptAction::Approve { remember: true });
    }
}

#[test]
fn the_smallest_terminals_still_say_that_the_change_is_being_read() {
    let card = write(FileChange::Modified, (2, 1));
    for rows in 2..8 {
        let (vt, _ui) = shown(rows, 40, ApprovalRequest::new(&card));
        expect(&vt, &["Reading the change…"]);
    }
}

#[test]
fn the_keys_reach_every_row_of_a_long_diff_and_stop_at_its_ends() {
    let (vt, mut ui) = shown(14, 80, long(200));
    expect(
        &vt,
        &["row 1 end", "lines 1 to", "of 200; ↑ ↓ or Space to move"],
    );
    expect(&vt, &["? allow write", "a approve"]);
    for _ in 0..3 {
        press(&mut ui, ComposerKey::Up);
    }
    press(&mut ui, ComposerKey::Down);
    expect_none(&vt, "row 1 end");
    expect(&vt, &["row 2 end"]);
    press(&mut ui, ComposerKey::Char(' '));
    expect(&vt, &["row 12 end", "lines 12 to"]);
    for _ in 0..40 {
        press(&mut ui, ComposerKey::Char(' '));
    }
    expect(&vt, &["row 200 end", "to 200 of 200"]);
    press(&mut ui, ComposerKey::Up);
    expect_none(&vt, "row 200 end");
    press(&mut ui, ComposerKey::End);
    expect(&vt, &["row 200 end"]);
    press(&mut ui, ComposerKey::Home);
    expect(&vt, &["row 1 end"]);
}

#[test]
fn every_row_of_a_wrapped_line_can_be_reached() {
    let words: String = (0..200).map(|n| format!("w{n:03} ")).collect();
    let card = write(FileChange::Modified, (1, 0));
    let text = format!("--- a/notes/plan.md\n+++ b/notes/plan.md\n@@ -1,0 +1,1 @@\n+{words}\n");
    let (vt, mut ui) = shown(14, 34, ready(&card, &text));
    let mut seen = String::new();
    for _ in 0..60 {
        seen.push_str(&vt.screen().join("\n"));
        press(&mut ui, ComposerKey::Down);
    }
    for n in 0..200 {
        assert!(
            seen.contains(&format!("w{n:03}")),
            "w{n:03} was never shown"
        );
    }
}

#[test]
fn a_repaint_with_the_same_change_keeps_the_place() {
    let (vt, mut ui) = shown(14, 80, long(200));
    press(&mut ui, ComposerKey::Char(' '));
    expect(&vt, &["row 11 end"]);
    ui.set_approval(Some(long(200).with_queue(1, 2)));
    ui.draw(None).unwrap();
    expect(&vt, &["row 11 end", "this is 1 of 2"]);
}

#[test]
fn small_terminals_keep_the_question_and_the_keys() {
    for (rows, cols) in [(4, 20), (5, 40), (6, 10), (8, 24), (3, 80), (2, 1)] {
        let (vt, mut ui) = shown(rows, cols, long(300));
        for key in [ComposerKey::End, ComposerKey::Up, ComposerKey::Char(' ')] {
            press(&mut ui, key);
        }
        let screen = vt.screen();
        if cols >= 20 {
            assert!(
                screen.iter().any(|row| row.starts_with("? allow")),
                "{rows}x{cols}: {screen:#?}"
            );
        }
    }
}

#[test]
fn a_diff_never_carries_control_sequences_to_the_terminal() {
    let card = write(FileChange::Modified, (1, 0));
    let text = "--- a/notes/plan.md\n+++ b/notes/plan.md\n@@ -1,0 +1,1 @@\n+a\x1b[2Jb\u{202e}c\n";
    let (vt, _ui) = shown(16, 80, ready(&card, text));
    expect(&vt, &["  1 + a[2Jbc", "? allow write"]);
}

#[test]
fn the_reason_editor_hides_the_diff_and_answers_still_work() {
    let mut prompt = ApprovalPrompt::new(long(30));
    let press =
        |prompt: &mut ApprovalPrompt, ch| prompt.apply(PromptKey::Key(ComposerKey::Char(ch)));
    assert!(press(&mut prompt, ' ') == PromptAction::Edited);
    assert!(press(&mut prompt, 'a') == PromptAction::Approve { remember: false });
    let (vt, mut ui) = shown(16, 80, long(30));
    ui.prompt_key(PromptKey::Key(ComposerKey::Char('d')));
    ui.draw(None).unwrap();
    expect(&vt, &["deny write: reason for the model"]);
    expect_none(&vt, "row 1 end");
}

#[test]
fn a_finished_script_says_what_it_did_with_files() {
    for (counts, wanted) in [
        (
            (41, 0, 1),
            Some("Read 41 files, made 1 change in the scratch folder"),
        ),
        ((0, 0, 0), None),
    ] {
        let mut state = completed_tool("done", 0);
        let ToolCallState::Completed(result) = &mut state else {
            panic!("a completed tool");
        };
        let mut digest = ChildDigest::default();
        digest.files.files_read = counts.0;
        digest.files.listings = counts.1;
        digest.files.scratch_writes = counts.2;
        result.child_digest = Some(digest);
        let mut call = tool(2, state, None);
        if let client_state::view::TranscriptEntry::Tool(call) = &mut call {
            call.tool = "run_script".to_owned();
        }
        let vt = Vt::new(16, 80);
        let mut ui = terminal(&vt);
        let entries = vec![user(1, "count"), call];
        let session = view(1, vec![turn(1, entries, Some(TurnOutcome::Completed))]);
        ui.draw(Some(&session)).unwrap();
        match wanted {
            Some(wanted) => expect(&vt, &[wanted]),
            None => expect_none(&vt, "scratch"),
        }
    }
}
