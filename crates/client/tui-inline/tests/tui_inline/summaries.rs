//! Where scrollback says that older messages were summarised, and what the session cost.
use std::sync::Arc;

use client_state::re_exports::{ItemId, ProfileId, Timestamp, TurnId};
use client_state::view::{
    Actor, ContentView, ContextAnchor, ContextPlace, ContextRootView, ContextSeed, CostView,
    FailureClass, MessageOrigin, SessionView, SummaryCause, SummaryProblem, SummarySpent,
    SummaryState, SummaryView, TranscriptEntry, TurnOutcome, TurnState, UsageView,
};
use hn_code_tui_inline::{Committer, WrapWidth};
use id_base::{ContextRootId, SummaryId};

use crate::common::{done, turn, user, view};

const RUN: SummaryId = SummaryId::from_bytes([30; 16]);
const ROOT: ContextRootId = ContextRootId::from_bytes([40; 16]);
const DONE: Option<TurnOutcome> = Some(TurnOutcome::Completed);
const WIDE: WrapWidth = WrapWidth::Unbounded;

fn spent(cents: u64) -> SummarySpent {
    SummarySpent {
        usage: UsageView {
            cost: Some(CostView::from_pico(cents * 10_000_000_000)),
            ..UsageView::default()
        },
        ..SummarySpent::default()
    }
}

fn run(turn: TurnId, state: SummaryState) -> SummaryView {
    SummaryView {
        id: RUN,
        item: ItemId::from_bytes([31; 16]),
        place: ContextPlace {
            turn,
            before_round: None,
        },
        cause: SummaryCause::Command,
        focus: None,
        profile: ProfileId::from_bytes([1; 16]),
        provider_kind: String::from("openai"),
        model: String::from("gpt-6"),
        tokens_before: 99_000,
        by: Actor::Master,
        started_at: Timestamp::UNIX_EPOCH,
        state,
    }
}

fn talk() -> SessionView {
    let mut turns = vec![
        turn(1, vec![user(1, "fix it"), done(1, "Fixed.")], DONE),
        turn(2, vec![user(2, "test it"), done(2, "Tested.")], DONE),
    ];
    for turn in &mut turns {
        turn.usage.cost = Some(CostView::from_pico(20_000_000_000));
    }
    view(1, turns)
}

fn with_run(state: SummaryState) -> SessionView {
    let mut view = talk();
    let turn = view.turns[1].id;
    view.summaries.runs = vec![Arc::new(run(turn, state))];
    view
}

fn written() -> SessionView {
    let mut view = with_run(SummaryState::Written {
        root: ROOT,
        spent: spent(3),
        at: Timestamp::UNIX_EPOCH,
    });
    let (first, second) = (view.turns[0].id, view.turns[1].id);
    view.summaries.roots = vec![Arc::new(ContextRootView {
        id: ROOT,
        previous: None,
        place: ContextPlace {
            turn: second,
            before_round: None,
        },
        anchor: ContextAnchor {
            turn: first,
            round: None,
        },
        seed: ContextSeed::Summary {
            run: RUN,
            text: ContentView::Inline(String::from("## Goal")),
        },
        plan: None,
        kept: Vec::new(),
        at: Timestamp::UNIX_EPOCH,
    })];
    Arc::make_mut(&mut view.turns[1]).context_root = Some(ROOT);
    view
}

fn printed(committer: &mut Committer, view: &SessionView, width: WrapWidth) -> Vec<String> {
    let advance = committer.advance(Some(view), width, usize::MAX);
    let rows = advance.history().iter().map(|row| row.text().to_owned());
    rows.filter(|row| !row.is_empty()).collect()
}

#[test]
fn a_summary_runs_below_the_transcript_and_then_leaves_its_marker_once() {
    let mut committer = Committer::new();
    let before = printed(&mut committer, &talk(), WIDE);
    assert_eq!(
        before.last().unwrap(),
        "in 0, out 0, $0.02, $0.04 for the whole session"
    );
    let running = committer.advance(Some(&with_run(SummaryState::STARTED)), WIDE, usize::MAX);
    assert!(running.history().is_empty());
    assert_eq!(running.live()[0].text(), "─ Summarising earlier messages…");
    let rows = printed(&mut committer, &written(), WIDE);
    assert_eq!(rows[0], "─ Earlier messages summarised by gpt-6");
    assert_eq!(rows[2], "  About 99k tokens before, cost $0.03");
    assert!(
        rows[3].contains("hn-code sessions undo-summary"),
        "{rows:?}"
    );
    // The undo changes what the model reads, not what was printed.
    let mut undone = written();
    Arc::make_mut(&mut undone.turns[1]).context_root = None;
    let advance = committer.advance(Some(&undone), WIDE, usize::MAX);
    assert!(!advance.clear() && advance.history().is_empty());
}

#[test]
fn the_marker_names_the_commands_of_the_terminal() {
    let narrow = WrapWidth::Columns(200);
    let mut undone = written();
    let rows = printed(&mut Committer::new(), &undone, narrow);
    let hint = "  /summary prints it, /summary undo undoes it.";
    assert_eq!(rows.last().unwrap(), hint);
    Arc::make_mut(&mut undone.turns[1]).context_root = None;
    let rows = printed(&mut Committer::new(), &undone, narrow);
    assert_eq!(rows.last().unwrap(), "  /summary redo uses it again.");
}

#[test]
fn a_failed_summary_says_that_nothing_was_removed() {
    let failed = with_run(SummaryState::Failed {
        problem: SummaryProblem::Model(FailureClass::ProviderTimeout),
        message: None,
        spent: SummarySpent::default(),
        at: Timestamp::UNIX_EPOCH,
    });
    let rows = printed(&mut Committer::new(), &failed, WIDE);
    let title = "─ Could not summarise earlier messages. Nothing was removed.";
    assert!(rows.iter().any(|row| row == title), "{rows:?}");
    assert_eq!(rows.last().unwrap(), "  Try again later.");
}

#[test]
fn a_summary_between_two_steps_stands_between_them() {
    let mut view = written();
    let turn = view.turns[1].id;
    let place = ContextPlace {
        turn,
        before_round: Some(1),
    };
    Arc::make_mut(&mut view.summaries.runs[0]).place = place;
    Arc::make_mut(&mut view.summaries.roots[0]).place = place;
    let rows = printed(&mut Committer::new(), &view, WIDE);
    let at = |text: &str| rows.iter().position(|row| row.contains(text)).unwrap();
    assert!(at("test it") < at("summarised by") && at("summarised by") < at("Tested."));
}

/// The second response still runs; its summary stands before round 2, for which a message came.
fn between(state: SummaryState, noted: bool) -> SessionView {
    let mut view = written();
    let place = ContextPlace {
        turn: view.turns[1].id,
        before_round: Some(2),
    };
    if !matches!(state, SummaryState::Written { .. }) {
        view.summaries.roots.clear();
    }
    for root in &mut view.summaries.roots {
        Arc::make_mut(root).place = place;
    }
    let run = Arc::make_mut(&mut view.summaries.runs[0]);
    (run.place, run.cause, run.state) = (place, SummaryCause::Automatic, state);
    let turn = Arc::make_mut(&mut view.turns[1]);
    turn.state = still_running();
    if noted {
        let mut note = user(9, "mind the tests");
        if let TranscriptEntry::User(message) = &mut note {
            message.origin = MessageOrigin::Steer {
                item_id: ItemId::from_bytes([9; 16]),
                before_round: 2,
            };
        }
        turn.entries.push(note);
    }
    view
}

fn second_round(text: &str) -> TranscriptEntry {
    let mut entry = done(5, text);
    if let TranscriptEntry::Block(block) = &mut entry {
        block.round = 2;
    }
    entry
}

fn still_running() -> TurnState {
    TurnState::Running {
        phase: None,
        ahead: None,
        round: 1,
        since: Timestamp::UNIX_EPOCH,
    }
}

#[test]
fn a_summary_that_starts_after_a_message_was_printed_goes_below_it() {
    let mut committer = Committer::new();
    let mut before = between(SummaryState::STARTED, true);
    before.summaries.runs.clear();
    let first = printed(&mut committer, &before, WIDE);
    assert!(
        first.last().unwrap().contains("mind the tests"),
        "{first:?}"
    );
    let running = committer.advance(
        Some(&between(SummaryState::STARTED, true)),
        WIDE,
        usize::MAX,
    );
    assert!(
        !running.clear() && running.history().is_empty(),
        "{running:?}"
    );
    assert_eq!(running.live()[0].text(), "─ Summarising earlier messages…");
    let state = SummaryState::Written {
        root: ROOT,
        spent: spent(3),
        at: Timestamp::UNIX_EPOCH,
    };
    let mut after = between(state, true);
    let rows = printed(&mut committer, &after, WIDE);
    assert_eq!(rows[0], "─ Earlier messages summarised by gpt-6");
    assert!(rows.iter().all(|row| !row.contains("path switched")));
    // What follows is printed once more below it, and nothing twice.
    let turn = Arc::make_mut(&mut after.turns[1]);
    turn.entries.push(second_round("Retested."));
    assert_eq!(printed(&mut committer, &after, WIDE), ["Retested."]);
}

#[test]
fn a_failed_automatic_summary_leaves_its_marker_and_the_response_goes_on() {
    let mut committer = Committer::new();
    let running = committer.advance(
        Some(&between(SummaryState::STARTED, false)),
        WIDE,
        usize::MAX,
    );
    assert!(
        running.live()[1]
            .text()
            .contains("Little of the model's space")
    );
    let mut failed = between(
        SummaryState::Failed {
            problem: SummaryProblem::UnusableAnswer,
            message: None,
            spent: SummarySpent::default(),
            at: Timestamp::UNIX_EPOCH,
        },
        false,
    );
    let rows = printed(&mut committer, &failed, WIDE);
    assert!(rows[0].contains("Could not summarise"), "{rows:?}");
    assert!(
        rows.last().unwrap().contains("goes on without it"),
        "{rows:?}"
    );
    let turn = Arc::make_mut(&mut failed.turns[1]);
    turn.entries.push(second_round("Retested."));
    assert_eq!(printed(&mut committer, &failed, WIDE), ["Retested."]);
}
