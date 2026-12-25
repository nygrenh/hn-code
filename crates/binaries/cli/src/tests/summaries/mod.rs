//! Summaries in the inline UI and in JSON: slash commands, notices, status and records.
use crate::prelude::*;

use std::sync::Arc;

use client_present::SummariseText;
use client_state::re_exports::{ItemId, ProfileId, Timestamp, TurnId};
use client_state::view::{
    Actor, ContentView, ContextAnchor, ContextPlace, ContextRootView, ContextSeed, ContextUsage,
    CostView, SessionStatus, SessionView, SummaryCause, SummaryHold, SummarySpent, SummaryState,
    SummaryView, TokenBasis, TurnOutcome, TurnPhase, TurnState, UsageLevel, UsageParts, UsageView,
    UsageWindow,
};
use id_base::{ContextRootId, SummaryId};

use super::transcript::{FIRST, TURN, completed, finished, view};
use crate::plain::JsonSink;
use crate::tui::actions::summary::Seen;
use crate::tui::commands::{Slash, parse};
use crate::tui::status::{Clock, session_parts};

const RUN: SummaryId = SummaryId::from_bytes([30; 16]);
const ROOT: ContextRootId = ContextRootId::from_bytes([40; 16]);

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

fn talk(state: SummaryState) -> SessionView {
    let mut view = view(
        &[(FIRST, completed("Done."))],
        finished(TurnOutcome::Completed),
    );
    view.status = SessionStatus::Idle;
    view.summaries.runs = vec![Arc::new(run(TURN, state))];
    view
}

fn written() -> SessionView {
    let mut view = talk(SummaryState::Written {
        root: ROOT,
        spent: spent(3),
        at: Timestamp::UNIX_EPOCH,
    });
    view.summaries.roots = vec![Arc::new(ContextRootView {
        id: ROOT,
        previous: None,
        place: ContextPlace {
            turn: TURN,
            before_round: None,
        },
        anchor: ContextAnchor {
            turn: TURN,
            round: Some(1),
        },
        seed: ContextSeed::Summary {
            run: RUN,
            text: ContentView::Inline(String::from("## Goal")),
        },
        plan: None,
        kept: Vec::new(),
        at: Timestamp::UNIX_EPOCH,
    })];
    Arc::make_mut(&mut view.turns[0]).context_root = Some(ROOT);
    view
}

fn undone() -> SessionView {
    let mut view = written();
    Arc::make_mut(&mut view.turns[0]).context_root = None;
    view
}

#[test]
fn the_slash_commands_write_print_undo_and_redo() {
    let focus = Some(String::from("the parser"));
    let ask = Slash::Summarise(SummariseText::Ask(focus));
    assert_eq!(parse("/summarise the parser"), Some(ask));
    assert_eq!(parse("/summary"), Some(Slash::Summary));
    assert_eq!(parse("/summary undo"), Some(Slash::UndoSummary));
    assert_eq!(parse("/summary redo"), Some(Slash::RedoSummary));
    for bad in ["/summary now", "/summary undo it"] {
        assert!(matches!(parse(bad), Some(Slash::Unknown(_))), "{bad}");
    }
}

#[test]
fn an_undo_or_redo_of_any_client_is_told_and_a_new_summary_is_not() {
    let seen = |view: &SessionView| Seen::of(view).expect("the history is there");
    let (written, undone) = (written(), undone());
    let undo = seen(&written).notice(&undone);
    assert!(undo.is_some_and(|text| text.contains("older messages again")));
    let redo = seen(&undone).notice(&written);
    assert!(redo.is_some_and(|text| text.contains("instead of")));
    assert_eq!(seen(&written).notice(&written), None);
    let before = seen(&talk(SummaryState::STARTED));
    assert_eq!(before.notice(&written), None, "its marker says so");
}

#[test]
fn the_status_line_says_that_a_summary_is_written_and_how_to_stop_it() {
    let parts = session_parts(&talk(SummaryState::STARTED), false, Clock::UTC, None);
    let parts = parts.join("   ");
    assert!(parts.contains("summarising earlier messages"), "{parts}");
    assert!(parts.ends_with("Esc stop"), "{parts}");
    let queued = SummaryState::Running {
        phase: Some(TurnPhase::QueuedForModel),
        ahead: Some(2),
    };
    let parts = session_parts(&talk(queued), false, Clock::UTC, None).join("   ");
    assert!(
        parts.contains("summarising earlier messages: waiting for the model, 2 ahead"),
        "{parts}"
    );
}

#[test]
fn a_summary_between_two_steps_of_a_response_is_in_the_status_line() {
    let mut view = talk(SummaryState::Running {
        phase: Some(TurnPhase::QueuedForModel),
        ahead: Some(2),
    });
    let turn = Arc::make_mut(&mut view.turns[0]);
    turn.state = TurnState::Running {
        phase: Some(TurnPhase::RunningTool),
        ahead: None,
        round: 1,
        since: Timestamp::UNIX_EPOCH,
    };
    view.status = SessionStatus::Running;
    let run = Arc::make_mut(&mut view.summaries.runs[0]);
    run.place.before_round = Some(2);
    let parts = session_parts(&view, false, Clock::UTC, None).join("   ");
    let wanted = "summarising earlier messages: waiting for the model, 2 ahead (";
    assert!(parts.contains(wanted), "{parts}");
    assert!(!parts.contains("using a tool"), "{parts}");
    assert!(parts.ends_with("Esc stop"), "{parts}");
    Arc::make_mut(&mut view.summaries.runs[0]).state = SummaryState::STARTED;
    let parts = session_parts(&view, false, Clock::UTC, None).join("   ");
    assert!(parts.contains("summarising earlier messages ("), "{parts}");
}

#[test]
fn json_has_one_record_of_a_summary_and_the_cost_of_the_session() {
    let mut sink = JsonSink::new();
    let running = sink.records(&talk(SummaryState::STARTED));
    let turn = running.last().expect("the turn ended");
    assert_eq!(turn["type"], "turn_finished");
    let records = sink.records(&written());
    assert_eq!(records.len(), 1);
    let (record, root) = (&records[0], &records[0]["root"]);
    assert_eq!(
        (&record["type"], &root["text"]),
        (&"summary".into(), &"## Goal".into())
    );
    assert_eq!(root["standing"], "in_use");
    assert_eq!(root["run"]["model"], "gpt-6");
    assert_eq!(root["run"]["cause"], "command");
    assert_eq!(root["run"]["usage"]["cost_usd"], "0.03");
    assert!(sink.records(&undone()).is_empty());
    let whole = JsonSink::new().records(&written());
    let turn = whole
        .iter()
        .find(|record| record["type"] == "turn_finished");
    assert_eq!(turn.expect("it ended")["session_cost_usd"], "0.03");
}

#[test]
fn json_says_until_when_automatic_summaries_wait() {
    let mut usage = ContextUsage {
        window: UsageWindow::Unknown { assumed: 128_000 },
        used: 90_000,
        basis: TokenBasis::Adjusted,
        input_limit: 112_000,
        reply_reserve: 16_000,
        summary_reserve: 14_000,
        hold: SummaryHold::None,
        summary_at: 98_000,
        until_summary: 8_000,
        level: UsageLevel::Near,
        cached: None,
        parts: UsageParts {
            instructions: 6_000,
            root: 0,
            conversation: 75_000,
            latest_results: 9_000,
        },
        head_seq: 1,
        leaf: None,
        root: None,
        profile: ProfileId::from_bytes([1; 16]),
        model: String::from("gpt-6"),
    };
    let said = |usage: &ContextUsage| crate::output::context(usage);
    assert_eq!(said(&usage)["summary_at_tokens"], 98_000);
    assert!(said(&usage)["summary_hold"].is_null());
    usage.hold = SummaryHold::UntilFull;
    let hold = &said(&usage)["summary_hold"];
    assert_eq!(
        (&hold["after"], &hold["until_tokens"]),
        (&"undone".into(), &112_000.into())
    );
    usage.hold = SummaryHold::Until(101_000);
    let hold = &said(&usage)["summary_hold"];
    assert_eq!(
        (&hold["after"], &hold["until_tokens"]),
        (&"failed".into(), &101_000.into())
    );
}
