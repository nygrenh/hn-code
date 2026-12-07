//! Tool rows, workspace actions, the approval prompt and the bell on a vt100 screen.
use client_state::view::{ToolCallState, TurnOutcome};
use hn_code_tui_inline::{
    ApprovalPrompt, ApprovalRequest, BellPolicy, ComposerKey, InlineOptions, InlineTerminal,
    PromptAction, PromptKey,
};

use crate::common::{
    Vt, action, approval, approval_id, completed_tool, count, done, live, running_tool, terminal,
    tool, turn, user, view,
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
        "  done · exit 0 · 1.5s",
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
    assert_eq!(count(&all, "  succeeded · exit 0 · 250ms"), 1, "{all:#?}");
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
            "a approve · d deny · r approve and remember run_command:run_process:argv=cargo · Esc stop"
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
    assert_eq!(has(&screen, "Enter deny · Esc back"), 1, "{screen:#?}");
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
