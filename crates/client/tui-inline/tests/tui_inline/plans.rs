//! A plan in scrollback, its question above the composer and the keys that answer it.
use std::sync::Arc;

use client_present::PlanChoice;
use client_state::re_exports::{DeviceId, ProfileId, Timestamp, ToolCallId, TurnId};
use client_state::view::{
    Actor, ContextUsage, PendingState, PlanDecision, PlanDecisionView, PlanStart, PlanView,
    SessionView, SummaryHold, SyncState, TokenBasis, TurnOutcome, UsageLevel, UsageParts,
    UsageWindow, WindowSource,
};
use hn_code_tui_inline::{ComposerKey, InlineTerminal, PlanAction, PlanRequest, PromptKey};
use id_base::PlanId;

use crate::common::{Vt, count, done, numbered, terminal, turn, user, view};

const DONE: Option<TurnOutcome> = Some(TurnOutcome::Completed);

fn plan_id(n: u8) -> PlanId {
    PlanId::from_bytes([n; 16])
}

fn plan(n: u8, on: u8, body: &str) -> Arc<PlanView> {
    Arc::new(PlanView {
        id: plan_id(n),
        turn: TurnId::from_bytes([on; 16]),
        call: ToolCallId::from_bytes([n; 16]),
        revises: (n > 1).then(|| plan_id(n - 1)),
        version: u32::from(n),
        title: format!("Add retry {n}"),
        body: body.to_owned(),
        proposed_at: Timestamp::from_unix_millis(0).unwrap(),
        decision: None,
        carried_by: Vec::new(),
    })
}

fn decide(view: &mut SessionView, n: usize, decision: PlanDecision) {
    let leaf = view.active_leaf.unwrap();
    let at = view.turns[0].started_at;
    Arc::make_mut(&mut view.plans.all[n]).decision = Some(PlanDecisionView {
        decision,
        by: Actor::Device(DeviceId::from_bytes([9; 32])),
        leaf,
        seq: 3,
        at,
    });
}

/// One finished turn that proposed plan 1 with `body`.
fn proposed(body: &str) -> SessionView {
    let entries = vec![user(1, "retry uploads"), done(1, "I wrote a plan.")];
    let mut view = view(1, vec![turn(1, entries, DONE)]);
    view.plans.all.push(plan(1, 1, body));
    view.context = Some(Box::new(ContextUsage {
        window: UsageWindow::Known {
            tokens: 128_000,
            source: WindowSource::Catalogue,
            used_percent: 41,
            summary_percent: 76,
        },
        used: 53_000,
        basis: TokenBasis::Adjusted,
        input_limit: 112_000,
        reply_reserve: 16_000,
        summary_reserve: 14_000,
        hold: SummaryHold::None,
        summary_at: 98_000,
        until_summary: 45_000,
        level: UsageLevel::Plenty,
        cached: None,
        parts: UsageParts {
            instructions: 6_000,
            root: 0,
            conversation: 47_000,
            latest_results: 0,
        },
        head_seq: 0,
        leaf: view.active_leaf,
        root: None,
        profile: ProfileId::from_bytes([8; 16]),
        model: "test".to_owned(),
    }));
    view
}

fn ask(terminal: &mut InlineTerminal<Vt>, view: &SessionView) {
    terminal.set_plan(PlanRequest::of(view, None, |_| None));
    terminal.draw(Some(view)).unwrap();
}

fn press(terminal: &mut InlineTerminal<Vt>, ch: char) -> PlanAction {
    terminal.plan_key(PromptKey::Key(ComposerKey::Char(ch)))
}

fn shown(vt: &Vt) -> String {
    vt.screen().join("\n")
}

#[test]
fn the_plan_is_printed_once_and_its_question_stays_above_the_composer() {
    let vt = Vt::new(24, 100);
    let mut terminal = terminal(&vt);
    let view = proposed("1. Add `RetryPolicy`.\n2. Test it.");
    ask(&mut terminal, &view);
    ask(&mut terminal, &view);
    assert_eq!(count(&vt.all(), "Plan: Add retry 1"), 1);
    assert_eq!(count(&vt.all(), "2. Test it."), 1);
    let screen = shown(&vt);
    assert!(
        screen.contains("! Plan ready for you: Add retry 1"),
        "{screen}"
    );
    assert!(
        screen.contains("Tab to choose: Start here, Start fresh, Not this plan"),
        "{screen}"
    );
    assert!(
        screen.contains("› Say what should change in the plan"),
        "{screen}"
    );
    assert!(!screen.contains('·'), "{screen}");
}

#[test]
fn a_plan_that_names_a_scratch_file_says_how_to_open_it() {
    let vt = Vt::new(24, 100);
    let mut terminal = terminal(&vt);
    let mut view =
        proposed("See `$HN_CODE_SCRATCH/notes.md`, /data/scratch/a.md and /tmp/other.md.");
    view.scratch_root = Some("/data/scratch".into());
    ask(&mut terminal, &view);
    let printed = vt.all();
    let offers: Vec<_> = printed
        .iter()
        .filter(|row| row.contains("/files"))
        .collect();
    assert_eq!(offers.len(), 2, "{printed:#?}");
    assert!(offers[0].starts_with("/files notes.md opens this file."));
    assert!(offers[1].starts_with("/files a.md opens this file."));
}

#[test]
fn letters_go_to_the_message_until_tab_and_enter_answers_nothing() {
    let vt = Vt::new(24, 100);
    let mut terminal = terminal(&vt);
    let view = proposed("Do it.");
    ask(&mut terminal, &view);
    for ch in "hfn".chars() {
        assert_eq!(press(&mut terminal, ch), PlanAction::Unhandled);
    }
    assert!(terminal.focus_plan());
    terminal.draw(Some(&view)).unwrap();
    let screen = shown(&vt);
    for row in [
        "  h Start here: keeps this conversation. 41% of the model's space is used.",
        "  f Start fresh: the model reads only this plan. Your history stays visible.",
        "  n Not this plan: puts the plan aside.",
        "  a Add a note (optional)",
        "  Both switch to \"Do the work\".",
    ] {
        assert!(screen.contains(row), "{row} in {screen}");
    }
    let enter = terminal.plan_key(PromptKey::Key(ComposerKey::Submit));
    assert_eq!(enter, PlanAction::Edited);
    assert_eq!(press(&mut terminal, '\t'), PlanAction::Leave);
    assert_eq!(press(&mut terminal, 'h'), PlanAction::Unhandled);
    // Any other letter starts a message.
    terminal.focus_plan();
    assert_eq!(press(&mut terminal, 'w'), PlanAction::Unhandled);
    assert!(!terminal.plan().unwrap().focused());
}

#[test]
fn every_answer_carries_the_note_and_is_given_once() {
    for (key, choice) in [
        ('h', PlanChoice::Here),
        ('F', PlanChoice::Fresh),
        ('n', PlanChoice::Aside),
    ] {
        let vt = Vt::new(24, 100);
        let mut terminal = terminal(&vt);
        let view = proposed("Do it.");
        ask(&mut terminal, &view);
        terminal.focus_plan();
        press(&mut terminal, 'a');
        for ch in "fine".chars() {
            assert_eq!(press(&mut terminal, ch), PlanAction::Edited);
        }
        terminal.draw(Some(&view)).unwrap();
        assert!(shown(&vt).contains("› fine"), "{}", shown(&vt));
        let kept = terminal.plan_key(PromptKey::Key(ComposerKey::Submit));
        assert_eq!(kept, PlanAction::Edited, "Enter keeps the note only");
        terminal.draw(Some(&view)).unwrap();
        assert!(shown(&vt).contains("a Note: fine"), "{}", shown(&vt));
        let note = String::from("fine");
        assert_eq!(
            press(&mut terminal, key),
            PlanAction::Answer { choice, note }
        );
        assert_eq!(press(&mut terminal, key), PlanAction::Unhandled);
    }
}

#[test]
fn an_answer_on_its_way_takes_the_keys_away_and_a_refusal_keeps_the_note() {
    let vt = Vt::new(24, 100);
    let mut terminal = terminal(&vt);
    let view = proposed("Do it.");
    ask(&mut terminal, &view);
    terminal.focus_plan();
    press(&mut terminal, 'a');
    press(&mut terminal, 'x');
    terminal.set_plan(PlanRequest::of(&view, None, |_| {
        Some(PendingState::InFlight)
    }));
    terminal.focus_plan();
    assert!(!terminal.plan().unwrap().focused());
    terminal.draw(Some(&view)).unwrap();
    assert!(
        shown(&vt).contains("  Sending your answer"),
        "{}",
        shown(&vt)
    );
    ask(&mut terminal, &view);
    terminal.focus_plan();
    terminal.draw(Some(&view)).unwrap();
    assert!(shown(&vt).contains("a Note: x"), "{}", shown(&vt));
}

#[test]
fn a_conversation_that_moved_on_takes_the_keys_back() {
    let vt = Vt::new(24, 100);
    let mut terminal = terminal(&vt);
    let before = proposed("Do it.");
    ask(&mut terminal, &before);
    terminal.focus_plan();
    let mut after = proposed("Do it.");
    let mut asked = turn(2, vec![user(2, "why?"), done(2, "Because.")], DONE);
    asked.parent = after.active_leaf;
    after.active_leaf = Some(asked.id);
    after.active_path.push(asked.id);
    after.turns.push(Arc::new(asked));
    ask(&mut terminal, &after);
    assert!(!terminal.plan().unwrap().focused());
    assert_eq!(
        terminal.plan().unwrap().request().leaf(),
        TurnId::from_bytes([2; 16])
    );
}

#[test]
fn nothing_is_asked_while_a_turn_runs_or_history_arrives() {
    let mut running = proposed("Do it.");
    Arc::make_mut(&mut running.turns[0]).state = turn(1, Vec::new(), None).state;
    assert_eq!(PlanRequest::of(&running, None, |_| None), None);
    let mut replaying = proposed("Do it.");
    replaying.sync = SyncState::CatchingUp;
    replaying.server_head_seq = 9;
    assert_eq!(PlanRequest::of(&replaying, None, |_| None), None);
}

#[test]
fn a_plan_put_aside_is_asked_about_only_on_request() {
    let mut view = proposed("Do it.");
    decide(&mut view, 0, PlanDecision::Rejected);
    assert_eq!(PlanRequest::of(&view, None, |_| None), None);
    let vt = Vt::new(24, 100);
    let mut terminal = terminal(&vt);
    terminal.set_plan(PlanRequest::of(&view, Some(plan_id(1)), |_| None));
    terminal.focus_plan();
    terminal.draw(Some(&view)).unwrap();
    let screen = shown(&vt);
    assert!(screen.contains("! Plan put aside: Add retry 1"), "{screen}");
    assert!(screen.contains("h Start here"), "{screen}");
    assert!(!screen.contains("n Not this plan"), "{screen}");
    assert_eq!(press(&mut terminal, 'n'), PlanAction::Unhandled);
}

#[test]
fn work_on_a_plan_shows_how_it_started_in_place_of_an_empty_message() {
    for (note, start, line) in [
        (
            "",
            PlanStart::Continue,
            "Started here from the accepted plan: Add retry 1",
        ),
        (
            "Keep the API.",
            PlanStart::Fresh,
            "Started fresh from the accepted plan: Add retry 1",
        ),
    ] {
        let mut view = proposed("Do it.");
        let mut work = turn(2, vec![user(2, note), done(2, "Done.")], DONE);
        work.parent = view.active_leaf;
        work.plan = Some(plan_id(1));
        let item = work.item_id;
        decide(&mut view, 0, PlanDecision::Accepted { start, item });
        view.active_leaf = Some(work.id);
        view.active_path.push(work.id);
        view.turns.push(Arc::new(work));
        let vt = Vt::new(40, 100);
        let mut terminal = terminal(&vt);
        ask(&mut terminal, &view);
        let all = vt.all();
        assert_eq!(count(&all, line), 1, "{all:#?}");
        let messages = all.iter().filter(|row| row.starts_with("› ")).count();
        // The first question, the note if there is one, and nothing for an empty message.
        assert_eq!(messages, 1 + usize::from(!note.is_empty()), "{all:#?}");
        assert!(terminal.plan().is_none());
    }
}

#[test]
fn a_replaced_plan_takes_one_line_when_the_history_is_printed_again() {
    let mut view = proposed("Old steps.");
    let mut second = turn(2, vec![user(2, "also downloads"), done(2, "Sure.")], DONE);
    second.parent = view.active_leaf;
    view.active_leaf = Some(second.id);
    view.active_path.push(second.id);
    view.turns.push(Arc::new(second));
    view.plans.all.push(plan(2, 2, "New steps."));
    let vt = Vt::new(40, 100);
    let mut terminal = terminal(&vt);
    ask(&mut terminal, &view);
    let all = vt.all();
    assert_eq!(count(&all, "Plan: Add retry 1. Replaced by version 2"), 1);
    assert_eq!(count(&all, "Old steps."), 0, "{all:#?}");
    assert_eq!(count(&all, "Plan, version 2: Add retry 2"), 1);
    assert!(shown(&vt).contains("Add retry 2 (Plan, version 2)"));
}

#[test]
fn small_terminals_keep_the_keys_and_the_message_field() {
    for (rows, cols) in [(8, 40), (6, 30), (5, 24), (24, 32)] {
        let vt = Vt::new(rows, cols);
        let mut terminal = terminal(&vt);
        let view = proposed(&numbered("step", 400));
        ask(&mut terminal, &view);
        assert!(shown(&vt).contains('›'), "{rows}x{cols}: {}", shown(&vt));
        terminal.focus_plan();
        terminal.draw(Some(&view)).unwrap();
        let screen = shown(&vt);
        if rows >= 6 {
            for key in ["h Start here", "f Start fresh", "n Not"] {
                assert!(screen.contains(key), "{rows}x{cols}: {key} in {screen}");
            }
        }
        assert!(
            screen
                .lines()
                .all(|row| row.chars().count() <= usize::from(cols)),
            "{screen}"
        );
        // The whole plan is in scrollback once, whatever the size.
        assert_eq!(count(&vt.all(), "step 0"), 1);
        assert_eq!(count(&vt.all(), "step 399"), 1);
    }
}
