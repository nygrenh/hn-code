//! Tool rows, workspace actions, the approval prompt and the bell on a vt100 screen.
use client_state::view::{
    ChildSummaryView, ContentView, ToolCallState, TranscriptEntry, TurnOutcome,
};
use hn_code_tui_inline::{
    ApprovalPrompt, ApprovalRequest, ArgsState, BellPolicy, ComposerKey, InlineOptions,
    InlineTerminal, PromptAction, PromptKey, ScriptOrigin,
};

use crate::common::{
    Vt, action, approval, approval_id, completed_tool, count, diff, done, live, running_tool,
    terminal, tool, turn, user, view,
};

fn started(rows: u16, cols: u16) -> (Vt, InlineTerminal<Vt>) {
    let vt = Vt::new(rows, cols);
    vt.feed(b"$ hn-code\r\n");
    let ui = terminal(&vt);
    (vt, ui)
}

fn has(rows: &[String], needle: &str) -> usize {
    rows.iter().filter(|row| row.contains(needle)).count()
}

#[test]
fn a_running_tool_row_stays_live_and_commits_once_when_complete() {
    let (vt, mut ui) = started(16, 60);
    let running = view(
        1,
        vec![turn(
            1,
            vec![
                user(1, "test it"),
                tool(
                    2,
                    running_tool(live("line 1\nline 2\n", "warning: x\n")),
                    None,
                ),
            ],
            None,
        )],
    );
    ui.draw(Some(&running)).unwrap();
    let screen = vt.screen();
    assert_eq!(
        has(&screen, "● run_command {\"argv\": [\"cargo\", \"test\"]}"),
        1,
        "{screen:#?}"
    );
    assert_eq!(has(&screen, "  running"), 1, "{screen:#?}");
    assert_eq!(has(&screen, "  │ line 2"), 1, "{screen:#?}");
    assert_eq!(has(&screen, "  │ warning: x"), 1, "{screen:#?}");
    assert_eq!(
        ui.committer().committed_len(),
        1,
        "only the user message is final"
    );

    let complete = |state| {
        view(
            1,
            vec![turn(
                1,
                vec![
                    user(1, "test it"),
                    tool(2, state, None),
                    done(3, "All good."),
                ],
                Some(TurnOutcome::Completed),
            )],
        )
    };
    ui.draw(Some(&complete(completed_tool("3 passed\n", 0))))
        .unwrap();
    ui.draw(Some(&complete(completed_tool("3 passed\n", 0))))
        .unwrap();
    let all = vt.all();
    for line in [
        "● run_command {\"argv\": [\"cargo\", \"test\"]}",
        "  done, exit 0, 1.5s",
        "  │ 3 passed",
        "  1 file changed, +3 −1",
        "    M src/lib.rs +3 −1",
        "All good.",
    ] {
        assert_eq!(count(&all, line), 1, "{line:?} once in {all:#?}");
    }
    assert_eq!(has(&all, "running"), 0, "live output superseded: {all:#?}");
    let header = all
        .iter()
        .position(|row| row.starts_with("● run_command"))
        .unwrap();
    let reply = all.iter().position(|row| row == "All good.").unwrap();
    assert!(header < reply, "tool row keeps transcript order");
}

#[test]
fn a_long_live_output_shows_only_its_tail() {
    let (vt, mut ui) = started(20, 40);
    let output: String = (0..30).map(|n| format!("out {n}\n")).collect();
    let running = view(
        1,
        vec![turn(
            1,
            vec![tool(1, running_tool(live(&output, "")), None)],
            None,
        )],
    );
    ui.draw(Some(&running)).unwrap();
    let screen = vt.screen();
    assert_eq!(has(&screen, "│ out 29"), 1, "{screen:#?}");
    assert_eq!(has(&screen, "│ out 24"), 0, "{screen:#?}");
    assert!(screen.len() <= 20);
}

#[test]
fn workspace_actions_run_live_and_commit_when_finished() {
    let (vt, mut ui) = started(16, 60);
    let mut session = view(1, vec![turn(1, vec![user(1, "hi")], None)]);
    session.workspace_actions = vec![action(5, "checking\n", None)];
    ui.draw(Some(&session)).unwrap();
    let screen = vt.screen();
    assert_eq!(has(&screen, "● run command: make lint"), 1, "{screen:#?}");
    assert_eq!(has(&screen, "│ checking"), 1, "{screen:#?}");

    session.workspace_actions = vec![action(5, "lint clean\n", Some(0))];
    ui.draw(Some(&session)).unwrap();
    ui.draw(Some(&session)).unwrap();
    let all = vt.all();
    assert_eq!(count(&all, "● run command: make lint"), 1, "{all:#?}");
    assert_eq!(count(&all, "  succeeded, exit 0, 250ms"), 1, "{all:#?}");
    assert_eq!(count(&all, "  │ lint clean"), 1, "{all:#?}");
    assert_eq!(has(&all, "checking"), 0, "{all:#?}");
}

#[test]
fn the_approval_prompt_replaces_the_composer_and_shows_the_rule() {
    let (vt, mut ui) = started(12, 100);
    let card = approval(7);
    let waiting = view(
        1,
        vec![turn(
            1,
            vec![
                user(1, "go"),
                tool(2, ToolCallState::Requested, Some(card.clone())),
            ],
            None,
        )],
    );
    ui.composer_mut().set_text("draft");
    let request =
        ApprovalRequest::new(&card).with_remember("run_command:run_process:argv=cargo".to_owned());
    ui.set_approval(Some(request));
    ui.draw(Some(&waiting)).unwrap();
    ui.draw(Some(&waiting)).unwrap();
    let screen = vt.screen();
    assert_eq!(has(&screen, "  awaiting approval"), 1, "{screen:#?}");
    assert_eq!(
        has(
            &screen,
            "? allow run_command [run a command]: {\"argv\": [\"cargo\", \"test\"]}"
        ),
        1,
        "{screen:#?}"
    );
    assert_eq!(
        has(
            &screen,
            "a approve   d deny   r approve and remember run_command:run_process:argv=cargo   Esc stop"
        ),
        1,
        "{screen:#?}"
    );
    assert_eq!(
        has(&screen, "› draft"),
        0,
        "the prompt takes the composer's place"
    );
    assert!(vt.cursor_hidden(), "no input cursor while choosing");

    assert_eq!(
        ui.prompt_key(PromptKey::Key(ComposerKey::Char('d'))),
        PromptAction::Edited
    );
    for ch in "too slow".chars() {
        ui.prompt_key(PromptKey::Key(ComposerKey::Char(ch)));
    }
    ui.draw(Some(&waiting)).unwrap();
    let screen = vt.screen();
    assert_eq!(
        has(&screen, "? deny run_command: reason for the model"),
        1,
        "{screen:#?}"
    );
    assert_eq!(has(&screen, "› too slow"), 1, "{screen:#?}");
    assert_eq!(has(&screen, "Enter deny   Esc back"), 1, "{screen:#?}");
    assert!(!vt.cursor_hidden(), "the reason editor shows its cursor");

    assert_eq!(
        ui.prompt_key(PromptKey::Key(ComposerKey::Submit)),
        PromptAction::Deny {
            reason: "too slow".to_owned()
        }
    );
    ui.draw(Some(&waiting)).unwrap();
    assert_eq!(has(&vt.screen(), "answer sent"), 1, "{:#?}", vt.screen());

    // The resolution arrives: the composer and its draft come back.
    ui.set_approval(None);
    ui.draw(Some(&waiting)).unwrap();
    let screen = vt.screen();
    assert_eq!(has(&screen, "› draft"), 1, "{screen:#?}");
    assert_eq!(has(&screen, "? "), 0, "{screen:#?}");
}

#[test]
fn prompt_keys_choose_approve_remember_deny_and_back() {
    let card = approval(1);
    let mut plain = ApprovalPrompt::new(ApprovalRequest::new(&card));
    assert_eq!(
        plain.apply(PromptKey::Cancel),
        PromptAction::Unhandled,
        "Esc stops"
    );
    assert_eq!(
        plain.apply(PromptKey::Key(ComposerKey::Char('r'))),
        PromptAction::Edited,
        "no rule offered, no remember"
    );
    assert_eq!(
        plain.apply(PromptKey::Key(ComposerKey::Char('y'))),
        PromptAction::Approve { remember: false }
    );
    assert!(plain.sent());
    assert_eq!(
        plain.apply(PromptKey::Key(ComposerKey::Char('a'))),
        PromptAction::Edited,
        "one answer per prompt"
    );

    let request = ApprovalRequest::new(&card).with_remember("x:run_process".to_owned());
    let mut remember = ApprovalPrompt::new(request.clone());
    assert_eq!(
        remember.apply(PromptKey::Key(ComposerKey::Char('R'))),
        PromptAction::Approve { remember: true }
    );

    let mut deny = ApprovalPrompt::new(request);
    deny.apply(PromptKey::Key(ComposerKey::Char('n')));
    assert!(deny.editing_reason());
    assert_eq!(deny.apply(PromptKey::Cancel), PromptAction::Edited);
    assert!(!deny.editing_reason(), "Esc leaves the editor");
    deny.apply(PromptKey::Key(ComposerKey::Char('d')));
    assert_eq!(
        deny.apply(PromptKey::Key(ComposerKey::Submit)),
        PromptAction::Deny {
            reason: String::new()
        },
        "an empty reason is allowed"
    );
}

#[test]
fn the_same_approval_keeps_its_prompt_state_and_a_new_one_resets_it() {
    let (_vt, mut ui) = started(10, 60);
    ui.set_approval(Some(ApprovalRequest::new(&approval(1))));
    ui.draw(None).unwrap();
    ui.prompt_key(PromptKey::Key(ComposerKey::Char('d')));
    ui.set_approval(Some(ApprovalRequest::new(&approval(1))));
    assert!(
        ui.prompt().unwrap().editing_reason(),
        "a redraw keeps the editor"
    );
    ui.set_approval(Some(ApprovalRequest::new(&approval(2))));
    let prompt = ui.prompt().unwrap();
    assert_eq!(prompt.request().approval(), approval_id(2));
    assert!(!prompt.editing_reason(), "a new approval starts over");
    assert_eq!(ui.prompt_key(PromptKey::Cancel), PromptAction::Unhandled);
    ui.set_approval(None);
    assert_eq!(
        ui.prompt_key(PromptKey::Key(ComposerKey::Char('a'))),
        PromptAction::Unhandled,
        "no prompt, no answer"
    );
}

#[test]
fn the_prompt_fits_a_tiny_terminal() {
    let (vt, mut ui) = started(3, 12);
    ui.set_approval(Some(
        ApprovalRequest::new(&approval(1))
            .with_remember("run_command:run_process:argv=cargo".to_owned()),
    ));
    ui.draw(None).unwrap();
    let screen = vt.screen();
    assert_eq!(screen.len(), 3);
    assert!(
        screen.iter().all(|row| row.chars().count() <= 12),
        "{screen:#?}"
    );
    assert!(
        has(&screen, "? allow") == 1,
        "the question stays: {screen:#?}"
    );
}

#[test]
fn the_bell_rings_without_disturbing_the_live_region() {
    let (vt, mut ui) = started(8, 30);
    ui.live_mut().set_status(Some("idle".to_owned()));
    ui.draw(None).unwrap();
    let before = vt.screen();
    ui.bell().unwrap();
    assert_eq!(vt.bells(), 1);
    assert_eq!(vt.screen(), before, "BEL draws nothing");
    ui.draw(None).unwrap();
    assert_eq!(vt.screen(), before);

    let quiet_vt = Vt::new(8, 30);
    let mut quiet = InlineTerminal::new(
        quiet_vt.clone(),
        InlineOptions::new().with_bell(BellPolicy::Off),
    )
    .unwrap();
    let writes = quiet_vt.writes();
    quiet.bell().unwrap();
    assert_eq!(quiet_vt.bells(), 0);
    assert_eq!(quiet_vt.writes(), writes, "a silenced bell writes nothing");
}

/// A `run_script` call in `state` with `summary` of its children.
fn script(state: ToolCallState, summary: ChildSummaryView) -> TranscriptEntry {
    let mut entry = tool(2, state, None);
    let TranscriptEntry::Tool(call) = &mut entry else {
        return entry;
    };
    call.tool = "run_script".to_owned();
    call.args = ContentView::Inline(
        r##"{"code": "import json\n# Rename the helper\nawait read_file(\"a\")"}"##.to_owned(),
    );
    call.child_summary = summary;
    entry
}

fn children() -> ChildSummaryView {
    let mut summary = ChildSummaryView {
        admitted: 9,
        started: 7,
        completed: 4,
        pending: 2,
        latest_tool: Some("read_file".to_owned()),
        latest_subject: Some("src/lib.rs".to_owned()),
        ..ChildSummaryView::default()
    };
    summary.statuses[0] = 3;
    summary.statuses[1] = 1;
    summary
}

#[test]
fn a_script_row_counts_its_calls_and_a_failed_script_reads_as_failed() {
    let (vt, mut ui) = started(16, 100);
    let shown = |state, outcome| view(1, vec![turn(1, vec![script(state, children())], outcome)]);
    ui.draw(Some(&shown(running_tool(live("", "")), None)))
        .unwrap();
    let screen = vt.screen();
    for line in [
        "● Running script Rename the helper",
        "  4 of 9 calls finished, 1 failed, 3 running, 2 waiting for approval",
        "  Latest: Reading src/lib.rs",
    ] {
        assert_eq!(count(&screen, line), 1, "{line:?} in {screen:#?}");
    }

    let failed = completed_tool("KeyError: 'a'\n", 1);
    ui.draw(Some(&shown(failed, Some(TurnOutcome::Completed))))
        .unwrap();
    let all = vt.all();
    for line in [
        "● Ran script Rename the helper",
        "  9 calls, 1 failed",
        "  failed, exit 1, 1.5s",
    ] {
        assert_eq!(count(&all, line), 1, "{line:?} in {all:#?}");
    }
    assert_eq!(
        has(&all, "done"),
        0,
        "a failed script is not done: {all:#?}"
    );
}

#[test]
fn a_script_approval_shows_its_place_its_line_and_the_missing_arguments() {
    let (vt, mut ui) = started(14, 100);
    let mut card = approval(3);
    let request = |card: &client_state::view::ApprovalView| {
        ApprovalRequest::new(card)
            .with_queue(2, 5)
            .with_script(ScriptOrigin::new(Some((7, "await run(cmd)".to_owned()))))
    };
    card.args = Some(diff().blob);
    ui.set_approval(Some(request(&card).with_args_state(ArgsState::Unavailable)));
    ui.draw(None).unwrap();
    ui.draw(None).unwrap();
    let screen = vt.screen();
    for text in [
        "Incomplete preview of the arguments. The complete arguments could not be read.",
        "line 7 of the script: await run(cmd)",
        "5 waiting for approval, this is 2 of 5",
        "Tab next approval   x deny all from this script",
    ] {
        assert_eq!(has(&screen, text), 1, "{text:?} in {screen:#?}");
    }
    assert_eq!(
        ui.prompt_key(PromptKey::Key(ComposerKey::Char('\t'))),
        PromptAction::Next
    );
    ui.set_approval(Some(
        request(&card).with_exact_args("{\"a\": 1}".to_owned()),
    ));
    ui.draw(None).unwrap();
    let screen = vt.screen();
    assert_eq!(has(&screen, "Incomplete"), 0, "{screen:#?}");
    assert_eq!(has(&screen, "{\"a\": 1}"), 1, "{screen:#?}");
    assert_eq!(
        ui.prompt_key(PromptKey::Key(ComposerKey::Char('x'))),
        PromptAction::DenyScript
    );
    assert!(ui.prompt().unwrap().sent());
}

#[test]
fn unread_arguments_never_block_a_refusal() {
    for state in [
        ArgsState::Incomplete,
        ArgsState::Reading,
        ArgsState::Unavailable,
    ] {
        let mut prompt =
            ApprovalPrompt::new(ApprovalRequest::new(&approval(1)).with_args_state(state));
        assert_eq!(
            prompt.apply(PromptKey::Key(ComposerKey::Char('d'))),
            PromptAction::Edited
        );
        assert!(matches!(
            prompt.apply(PromptKey::Key(ComposerKey::Submit)),
            PromptAction::Deny { .. }
        ));
    }
}

#[test]
fn a_question_too_long_for_the_terminal_says_what_is_cut() {
    let (vt, mut ui) = started(8, 40);
    let mut card = approval(1);
    card.args_preview = "x".repeat(2_000);
    ui.set_approval(Some(ApprovalRequest::new(&card)));
    ui.draw(None).unwrap();
    let screen = vt.screen();
    assert_eq!(has(&screen, "more rows; enlarge"), 1, "{screen:#?}");
    assert_eq!(has(&screen, "a approve"), 1, "{screen:#?}");
}

#[test]
fn an_answer_that_replay_has_not_confirmed_reads_as_catching_up() {
    let mut texts = Vec::new();
    for answered_ahead in [false, true] {
        let (vt, mut ui) = started(16, 80);
        let mut card = approval(2);
        card.answered_ahead = answered_ahead;
        let call = tool(2, ToolCallState::Requested, Some(card));
        let session = view(1, vec![turn(1, vec![user(1, "test it"), call], None)]);
        ui.draw(Some(&session)).unwrap();
        texts.push(has(&vt.screen(), "answered, catching up"));
    }
    assert_eq!(texts, [0, 1]);
}

#[test]
fn a_command_approval_names_its_subfolder_only() {
    let (vt, mut ui) = started(14, 100);
    for (args, shown) in [
        (r#"{"cwd":"crates/foo","command":"cargo test"}"#, 1),
        (r#"{"command":"cargo test"}"#, 0),
    ] {
        let request = ApprovalRequest::new(&approval(3)).with_exact_args(args.to_owned());
        ui.set_approval(Some(request));
        ui.draw(None).unwrap();
        let screen = vt.screen();
        assert_eq!(count(&screen, "  in crates/foo"), shown, "{screen:#?}");
    }
}
