//! Escape-stream scenarios: what a real terminal shows after each paint.
use client_state::view::TurnOutcome;
use hn_code_tui_inline::{ErrorKind, InlineOptions, InlineTerminal, ResizePolicy};

use crate::common::{
    Vt, count, done, numbered, open, open_with_prefix, terminal, thinking_done, turn, user, view,
};

fn started(rows: u16, cols: u16) -> (Vt, InlineTerminal<Vt>) {
    let vt = Vt::new(rows, cols);
    vt.feed(b"$ hn-code\r\n");
    let mut ui = terminal(&vt);
    ui.live_mut().set_status(Some("idle".to_owned()));
    (vt, ui)
}

/// Committed lines must each appear exactly once, in this order, somewhere in
/// scrollback plus screen.
fn assert_once_in_order(all: &[String], lines: &[&str]) {
    let mut from = 0;
    for line in lines {
        assert_eq!(count(all, line), 1, "{line:?} not exactly once in {all:#?}");
        let at = all.iter().position(|row| row == line).unwrap();
        assert!(at >= from, "{line:?} out of order in {all:#?}");
        from = at;
    }
}

#[test]
fn first_draw_anchors_at_the_cursor_and_keeps_prior_output() {
    let (vt, mut ui) = started(10, 30);
    ui.draw(None).unwrap();
    let screen = vt.screen();
    assert_eq!(&screen[..4], ["$ hn-code", "idle", "›", ""]);
    assert_eq!(vt.cursor(), (2, 2));
    assert!(!vt.cursor_hidden());
}

#[test]
fn final_rows_are_inserted_above_the_live_region_exactly_once() {
    let (vt, mut ui) = started(10, 30);
    let first = view(
        1,
        vec![turn(
            1,
            vec![user(1, "hello"), done(2, "world")],
            Some(TurnOutcome::Completed),
        )],
    );
    ui.draw(Some(&first)).unwrap();
    assert_eq!(
        vt.all(),
        [
            "$ hn-code",
            "› hello",
            "",
            "world",
            "",
            "─ completed",
            "",
            "idle",
            "›"
        ]
    );

    let writes = vt.writes();
    ui.draw(Some(&first)).unwrap();
    assert_eq!(vt.writes(), writes, "an unchanged view must not repaint");

    let second = view(
        1,
        vec![
            turn(
                1,
                vec![user(1, "hello"), done(2, "world")],
                Some(TurnOutcome::Completed),
            ),
            turn(2, vec![user(3, "again")], None),
        ],
    );
    ui.draw(Some(&second)).unwrap();
    let all = vt.all();
    assert_once_in_order(
        &all,
        &[
            "$ hn-code",
            "› hello",
            "world",
            "─ completed",
            "› again",
            "idle",
            "›",
        ],
    );
}

#[test]
fn live_region_grows_and_shrinks_without_stale_rows() {
    let (vt, mut ui) = started(12, 30);
    let streaming = |text: &str| view(1, vec![turn(1, vec![user(1, "q"), open(2, text)], None)]);

    ui.draw(Some(&streaming("one"))).unwrap();
    assert_eq!(
        &vt.screen()[..6],
        ["$ hn-code", "› q", "", "one", "idle", "›"]
    );

    ui.draw(Some(&streaming("one\ntwo\nthree\nfour"))).unwrap();
    assert_eq!(
        &vt.screen()[..9],
        [
            "$ hn-code",
            "› q",
            "",
            "one",
            "two",
            "three",
            "four",
            "idle",
            "›"
        ]
    );

    ui.draw(Some(&streaming("x"))).unwrap();
    assert_eq!(
        &vt.screen()[..7],
        ["$ hn-code", "› q", "", "x", "idle", "›", ""]
    );
    assert!(vt.screen()[6..].iter().all(String::is_empty));

    let complete = view(1, vec![turn(1, vec![user(1, "q"), done(2, "final")], None)]);
    ui.draw(Some(&complete)).unwrap();
    assert_eq!(
        &vt.screen()[..8],
        ["$ hn-code", "› q", "", "final", "", "idle", "›", ""]
    );
}

#[test]
fn an_open_block_taller_than_the_terminal_spills_its_head_into_scrollback() {
    let (vt, mut ui) = started(8, 30);
    let mut text = String::new();
    for step in 0..6 {
        text.push_str(&numbered(&format!("s{step}"), 5));
        let streaming = view(1, vec![turn(1, vec![user(1, "q"), open(2, &text)], None)]);
        ui.draw(Some(&streaming)).unwrap();
        let screen = vt.screen();
        assert_eq!(
            screen[6], "idle",
            "live region stays at the bottom: {screen:#?}"
        );
        assert_eq!(screen[7], "›");
    }
    text.push_str("tail");
    let complete = view(
        1,
        vec![turn(
            1,
            vec![user(1, "q"), done(2, &text)],
            Some(TurnOutcome::Completed),
        )],
    );
    ui.draw(Some(&complete)).unwrap();

    let all = vt.all();
    let mut expected = vec!["$ hn-code".to_owned(), "› q".to_owned()];
    expected.extend(text.lines().map(str::to_owned));
    let expected: Vec<&str> = expected.iter().map(String::as_str).collect();
    assert_once_in_order(&all, &expected);
    assert_once_in_order(&all, &["tail", "─ completed", "idle", "›"]);
}

#[test]
fn an_unclosed_code_fence_is_held_back_and_the_tail_is_clipped() {
    let (vt, mut ui) = started(8, 30);
    let fenced = format!("```\n{}", numbered("code", 20));
    let streaming = view(1, vec![turn(1, vec![open(2, &fenced)], None)]);
    ui.draw(Some(&streaming)).unwrap();
    let screen = vt.screen();
    assert_eq!(count(&vt.all(), "```"), 0, "an open fence must not spill");
    assert_eq!(screen[1], "…", "{screen:#?}");
    assert_eq!(screen[5], "code 19");

    let closed = format!("{fenced}```\nafter\n");
    let streaming = view(1, vec![turn(1, vec![open(2, &closed)], None)]);
    ui.draw(Some(&streaming)).unwrap();
    assert_eq!(count(&vt.all(), "```"), 2, "a closed fence spills");
}

#[test]
fn a_snapshot_missing_its_prefix_is_marked_and_completion_prints_it_whole() {
    let (vt, mut ui) = started(10, 30);
    let joined = view(
        1,
        vec![turn(1, vec![open_with_prefix(1, "middle\n", 6)], None)],
    );
    ui.draw(Some(&joined)).unwrap();
    assert_eq!(&vt.screen()[..3], ["$ hn-code", "[…]", "middle"]);
    let complete = view(1, vec![turn(1, vec![done(1, "start\nmiddle\n")], None)]);
    ui.draw(Some(&complete)).unwrap();
    assert_once_in_order(&vt.all(), &["$ hn-code", "start", "middle", "idle"]);
}

#[test]
fn completion_that_contradicts_spilled_text_is_flagged_and_printed_whole() {
    let (vt, mut ui) = started(6, 50);
    let streaming = view(1, vec![turn(1, vec![open(1, &numbered("old", 10))], None)]);
    ui.draw(Some(&streaming)).unwrap();
    assert!(count(&vt.all(), "old 0") == 1, "the head spilled");
    let complete = view(1, vec![turn(1, vec![done(1, "replaced\n")], None)]);
    ui.draw(Some(&complete)).unwrap();
    assert_once_in_order(
        &vt.all(),
        &[
            "old 0",
            "[earlier streamed text was superseded]",
            "replaced",
            "idle",
        ],
    );
}

#[test]
fn resize_without_reflow_repaints_only_the_live_region() {
    let (vt, mut ui) = started(10, 30);
    let long = "alpha beta gamma delta epsilon";
    let history = view(1, vec![turn(1, vec![user(1, "q"), done(2, long)], None)]);
    ui.draw(Some(&history)).unwrap();

    vt.resize(10, 20);
    ui.resize(vt.size());
    ui.draw(Some(&history)).unwrap();
    let screen = vt.screen();
    assert_eq!(count(&screen, "idle"), 1, "{screen:#?}");
    assert_eq!(count(&screen, "›"), 1);
    assert_eq!(
        screen[3], "alpha beta gamma del",
        "old rows keep their wrapping"
    );

    vt.resize(4, 20);
    ui.resize(vt.size());
    ui.draw(Some(&history)).unwrap();
    let all = vt.all();
    assert_eq!(count(&all, "idle"), 1, "{all:#?}");
    assert_eq!(count(&all, "› q"), 1);
    assert_eq!(&vt.screen()[2..], ["idle", "›"]);
}

#[test]
fn resize_with_reflow_replays_the_transcript_at_the_new_width() {
    let vt = Vt::new(10, 30);
    vt.feed(b"$ hn-code\r\n");
    let options = InlineOptions::new().with_resize(ResizePolicy::Reflow);
    let mut ui = InlineTerminal::new(vt.clone(), options).unwrap();
    let history = view(
        1,
        vec![turn(
            1,
            vec![user(1, "q"), done(2, "alpha beta gamma delta epsilon")],
            None,
        )],
    );
    ui.draw(Some(&history)).unwrap();

    vt.resize(10, 12);
    ui.resize(vt.size());
    ui.draw(Some(&history)).unwrap();
    let all = vt.all();
    assert_eq!(
        all,
        ["› q", "", "alpha beta", "gamma delta", "epsilon", "", "›"]
    );
}

#[test]
fn a_session_switch_clears_and_replays_the_new_transcript() {
    let (vt, mut ui) = started(10, 30);
    let first = view(1, vec![turn(1, vec![user(1, "first session")], None)]);
    ui.draw(Some(&first)).unwrap();
    let second = view(
        2,
        vec![turn(
            1,
            vec![user(1, "second session"), done(2, "answer")],
            None,
        )],
    );
    ui.draw(Some(&second)).unwrap();
    let all = vt.all();
    assert_eq!(count(&all, "› first session"), 0, "{all:#?}");
    assert_once_in_order(&all, &["› second session", "answer", "idle", "›"]);
}

#[test]
fn a_branch_switch_prints_a_separator_then_the_new_path_below_the_old_one() {
    let (vt, mut ui) = started(14, 60);
    let mut branched = view(
        1,
        vec![
            turn(1, vec![user(1, "root")], Some(TurnOutcome::Completed)),
            turn(2, vec![user(2, "old branch")], Some(TurnOutcome::Completed)),
            turn(3, vec![user(3, "new branch")], None),
        ],
    );
    let ids: Vec<_> = branched.turns.iter().map(|turn| turn.id).collect();
    std::sync::Arc::make_mut(&mut branched.turns[2]).parent = Some(ids[0]);
    branched.active_path = vec![ids[0], ids[1]];
    ui.draw(Some(&branched)).unwrap();
    branched.active_path = vec![ids[0], ids[2]];
    ui.draw(Some(&branched)).unwrap();
    let all = vt.all();
    assert_eq!(
        all[0], "$ hn-code",
        "a branch switch keeps scrollback: {all:#?}"
    );
    assert_eq!(count(&all, "› root"), 2, "{all:#?}");
    let separator = "── conversation path switched ──";
    assert_once_in_order(
        &all,
        &["› ‹1/2› old branch", separator, "› ‹2/2› new branch"],
    );
    let reprinted = all.iter().rposition(|row| row == "› root").unwrap();
    let marker = all.iter().position(|row| row == separator).unwrap();
    assert!(
        reprinted > marker,
        "the path is reprinted after the separator: {all:#?}"
    );
}

#[test]
fn a_turn_without_siblings_shows_no_branch_indicator() {
    let (vt, mut ui) = started(10, 40);
    let single = view(1, vec![turn(1, vec![user(1, "only")], None)]);
    ui.draw(Some(&single)).unwrap();
    assert_eq!(count(&vt.all(), "› only"), 1, "{:#?}", vt.all());
}

#[test]
fn a_session_switch_before_anything_was_printed_keeps_prior_output() {
    let (vt, mut ui) = started(10, 30);
    ui.draw(None).unwrap();
    let first = view(1, vec![turn(1, vec![user(1, "hi")], None)]);
    ui.draw(Some(&first)).unwrap();
    assert_once_in_order(&vt.all(), &["$ hn-code", "› hi"]);
}

#[test]
fn tiny_terminals_never_panic_and_keep_the_cursor_on_screen() {
    for (rows, cols) in [(1, 1), (1, 5), (2, 1), (2, 3), (3, 2), (4, 4)] {
        let vt = Vt::new(rows, cols);
        let mut ui = terminal(&vt);
        ui.live_mut().set_status(Some("status line".to_owned()));
        ui.composer_mut().set_text("typed text\nmore");
        let streaming = view(
            1,
            vec![turn(
                1,
                vec![user(1, "hello world"), open(2, &numbered("x", 9))],
                None,
            )],
        );
        ui.draw(Some(&streaming)).unwrap();
        let complete = view(
            1,
            vec![turn(
                1,
                vec![user(1, "hello world"), done(2, &numbered("x", 9))],
                None,
            )],
        );
        ui.draw(Some(&complete)).unwrap();
        let (row, col) = vt.cursor();
        assert!(
            row < rows && col < cols,
            "{rows}x{cols}: cursor {row},{col}"
        );
        assert!(
            vt.all()
                .iter()
                .all(|line| line.chars().count() <= usize::from(cols))
        );
    }
}

#[test]
fn wide_characters_wrap_by_display_width() {
    let (vt, mut ui) = started(10, 10);
    let wide = view(
        1,
        vec![turn(
            1,
            vec![done(1, "漢字漢字漢字"), thinking_done(2, "ab😀cdefgh😀")],
            None,
        )],
    );
    ui.draw(Some(&wide)).unwrap();
    let all = vt.all();
    assert_once_in_order(&all, &["漢字漢字漢", "字", "ab😀cdefgh", "😀"]);
    assert_eq!(vt.cell(1, 0), "漢");
    assert_eq!(vt.cell(1, 8), "漢");

    let vt = Vt::new(5, 1);
    let mut ui = terminal(&vt);
    ui.draw(Some(&view(1, vec![turn(1, vec![done(1, "漢")], None)])))
        .unwrap();
    assert_eq!(count(&vt.all(), "?"), 1, "a too-wide character becomes ?");
}

#[test]
fn escape_sequences_in_model_text_are_neutralised() {
    let (vt, mut ui) = started(10, 40);
    let hostile = view(
        1,
        vec![turn(
            1,
            vec![done(1, "evil\x1b[2J\x1b]0;title\x07 text\r\u{202e}x")],
            None,
        )],
    );
    ui.draw(Some(&hostile)).unwrap();
    let all = vt.all();
    assert_eq!(
        all[0], "$ hn-code",
        "a clear-screen in model text must not run"
    );
    assert_eq!(all[1], "evil[2J]0;title textx");
}

#[test]
fn finish_erases_the_live_region_and_restores_the_cursor() {
    let (vt, mut ui) = started(10, 30);
    ui.composer_mut().set_text("draft");
    let history = view(1, vec![turn(1, vec![user(1, "hi")], None)]);
    ui.draw(Some(&history)).unwrap();
    ui.finish().unwrap();
    assert_eq!(vt.all(), ["$ hn-code", "› hi"]);
    assert_eq!(vt.cursor(), (3, 0));
    assert!(!vt.cursor_hidden());
}

#[test]
fn suspend_and_resume_redraw_at_the_new_cursor_without_reprinting() {
    let (vt, mut ui) = started(10, 30);
    let history = view(1, vec![turn(1, vec![user(1, "hi")], None)]);
    ui.draw(Some(&history)).unwrap();
    ui.suspend().unwrap();
    vt.feed(b"[1]+ Stopped\r\n$ fg\r\n");
    ui.draw(Some(&history)).unwrap();
    assert_eq!(
        vt.all(),
        ["$ hn-code", "› hi", "", "[1]+ Stopped", "$ fg", "idle", "›"]
    );
}

#[test]
fn dropping_without_finish_still_erases_the_live_region() {
    let (vt, mut ui) = started(10, 30);
    ui.draw(None).unwrap();
    drop(ui);
    assert_eq!(vt.all(), ["$ hn-code"]);
    assert!(!vt.cursor_hidden());
}

#[test]
fn a_failed_write_is_reported_and_its_rows_are_not_repeated() {
    let (vt, mut ui) = started(10, 30);
    let history = view(1, vec![turn(1, vec![user(1, "once")], None)]);
    vt.set_failing(true);
    let error = ui.draw(Some(&history)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io);
    vt.set_failing(false);
    ui.draw(Some(&history)).unwrap();
    assert!(count(&vt.all(), "› once") <= 1);
    assert_eq!(
        count(&vt.screen(), "idle"),
        1,
        "the live region is repainted"
    );
}

#[test]
fn notices_print_above_the_live_region_and_are_not_replayed() {
    let (vt, mut ui) = started(10, 30);
    ui.notice("connection lost");
    ui.draw(None).unwrap();
    assert_once_in_order(&vt.all(), &["$ hn-code", "connection lost", "idle", "›"]);
}

#[test]
fn a_rejected_key_names_the_profile_and_the_fix() {
    use client_state::re_exports::ProfileId;
    use client_state::view::{FailureClass, TurnState};
    for named in [true, false] {
        let (vt, mut ui) = started(14, 120);
        let id = ProfileId::from_bytes([5; 16]);
        if named {
            let names = std::collections::HashMap::from([(id, "work".to_owned())]);
            ui.committer_mut().set_profile_names(names);
        }
        let mut failed = turn(1, vec![user(1, "hi")], Some(TurnOutcome::Failed));
        failed.profile = Some(id);
        if let TurnState::Finished(finish) = &mut failed.state {
            finish.failure_class = Some(FailureClass::ProviderAuth);
            finish.message = Some("provider authentication failed".to_owned());
        }
        ui.draw(Some(&view(1, vec![failed]))).unwrap();
        let text = vt.all().join("\n");
        assert!(text.contains("provider authentication failed"), "{text}");
        let fix = if named {
            "replace the API key with `hn-code profiles update \"work\" --set-key`"
        } else {
            "`hn-code profiles update <profile> --set-key`"
        };
        assert!(text.contains(fix), "{text}");
    }
}

#[test]
fn a_failed_turn_shows_its_hint_and_quotes_the_provider() {
    use client_state::view::{FailureClass, TurnState};
    let (vt, mut ui) = started(14, 200);
    let mut failed = turn(1, vec![user(1, "hi")], Some(TurnOutcome::Failed));
    if let TurnState::Finished(finish) = &mut failed.state {
        finish.failure_class = Some(FailureClass::ProviderModelUnavailable);
        finish.message =
            Some("the account's OpenRouter privacy settings allow no endpoint".to_owned());
        finish.provider_detail = Some("Free model training violation".to_owned());
    }
    ui.draw(Some(&view(1, vec![failed]))).unwrap();
    let text = vt.all().join("\n");
    assert!(!text.contains("provider_model_unavailable"), "{text}");
    assert_once_in_order(
        &vt.all(),
        &[
            "─ failed: the account's OpenRouter privacy settings allow no endpoint",
            "the model is unavailable: The model is unavailable with this account or profile's settings.",
            "pick another model with `/model NAME`",
            "Provider said: \"Free model training violation\"",
        ],
    );
}

#[test]
fn a_cut_reply_says_why_it_stopped_and_what_to_do() {
    use client_state::re_exports::{OutputLimit, ReplyCut};
    use client_state::view::TurnState;
    let (vt, mut ui) = started(14, 220);
    let mut cut = turn(1, vec![user(1, "hi")], Some(TurnOutcome::CutOff));
    if let TurnState::Finished(finish) = &mut cut.state {
        finish.cut = Some(ReplyCut::OutputLimit {
            output_tokens: 8_192,
            reasoning_tokens: 8_192,
            limit: OutputLimit::Provider,
        });
    }
    ui.draw(Some(&view(1, vec![cut]))).unwrap();
    let text = vt.all().join(" ");
    for part in [
        "─ the reply reached its output limit: It stopped after 8,192 tokens, all of them reasoning.",
        "Raise it there, set a higher output limit in the profile, or send a message to continue.",
    ] {
        assert!(text.contains(part), "{text}");
    }
}
