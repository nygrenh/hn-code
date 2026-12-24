//! Plans in the inline UI: slash commands, keys, notices and the status line.
use crate::prelude::*;

use std::sync::Arc;

use client_present::PlanChoice;
use client_state::re_exports::{DeviceId, Timestamp, ToolCallId};
use client_state::view::{
    Actor, Delivery, Mode, PlanDecision, PlanDecisionView, PlanOutcome, PlanRefusal, PlanStart,
    PlanView, SessionStatus, SessionView, TurnOutcome,
};
use id_base::PlanId;
use tui_inline::{ComposerKey, PlanRequest};

use super::history::terminal;
use super::transcript::{FIRST, ITEM, TURN, completed, finished, view};
use crate::commands::plans::answered_leaf;
use crate::plain::PlainSink;
use crate::tui::actions::plan::{decided_text, refusal_text};
use crate::tui::commands::{Slash, parse};
use crate::tui::render::{RenderMsg, Shown, UiEvent, apply};

const PLAN: PlanId = PlanId::from_bytes([60; 16]);
const OWN: DeviceId = DeviceId::from_bytes([1; 32]);
const OTHER: DeviceId = DeviceId::from_bytes([2; 32]);

fn planned(decision: Option<(PlanDecision, DeviceId)>) -> SessionView {
    let mut view = view(
        &[(FIRST, completed("I wrote a plan."))],
        finished(TurnOutcome::Completed),
    );
    view.status = SessionStatus::Idle;
    let at = Timestamp::from_unix_millis(0).unwrap();
    view.plans.all.push(Arc::new(PlanView {
        id: PLAN,
        turn: TURN,
        call: ToolCallId::from_bytes([61; 16]),
        revises: None,
        version: 1,
        title: String::from("Add retry"),
        body: String::from("1. Do it."),
        proposed_at: at,
        decision: decision.map(|(decision, by)| PlanDecisionView {
            decision,
            by: Actor::Device(by),
            leaf: TURN,
            seq: 5,
            at,
        }),
        carried_by: Vec::new(),
    }));
    view
}

const HERE: PlanDecision = PlanDecision::Accepted {
    start: PlanStart::Continue,
    item: ITEM,
};

#[test]
fn slash_plan_is_short_for_mode_plan() {
    assert_eq!(parse("/plan"), parse("/mode plan"));
    assert_eq!(parse("/plan"), Some(Slash::Mode(Some(Mode::Plan))));
    assert_eq!(parse("/plan answer"), Some(Slash::AnswerPlan));
    assert_eq!(parse("/context"), Some(Slash::Context));
    for bad in ["/plan now", "/plan answer me", "/context all"] {
        assert!(matches!(parse(bad), Some(Slash::Unknown(_))), "{bad}");
    }
}

#[test]
fn typing_starts_a_message_and_only_tab_leads_to_an_answer() {
    let mut terminal = terminal();
    let mut shown = Shown::default();
    let mut send = |message| apply(&mut terminal, &mut shown, message).unwrap();
    let key = |ch| RenderMsg::Key(ComposerKey::Char(ch));
    let request = PlanRequest::of(&planned(None), None, |_| None);
    assert!(request.is_some());
    send(RenderMsg::Plan(request.clone()));
    for ch in "how".chars() {
        assert!(send(key(ch)).is_none());
    }
    let Some(UiEvent::Submitted { text, .. }) = send(RenderMsg::Submit(Delivery::NextTurn)) else {
        panic!("typing goes to the message");
    };
    assert_eq!(text, "how");
    assert!(send(key('\t')).is_none());
    assert!(send(RenderMsg::Submit(Delivery::NextTurn)).is_none());
    // A repaint with the same facts leaves the keys where they are.
    send(RenderMsg::Plan(request));
    let Some(UiEvent::AnswerPlan {
        plan,
        leaf,
        choice,
        note,
    }) = send(key('f'))
    else {
        panic!("f answers");
    };
    assert_eq!((plan, leaf, choice), (PLAN, TURN, PlanChoice::Fresh));
    assert_eq!(note, "");
    assert!(send(key('f')).is_none(), "one answer only");
    // Esc leaves the question first and stops a response only after that.
    send(key('\t'));
    assert!(matches!(send(RenderMsg::Escape), Some(UiEvent::LeftPlan)));
    assert!(matches!(send(RenderMsg::Escape), Some(UiEvent::Stop)));
}

#[test]
fn without_a_plan_tab_is_text() {
    let mut terminal = terminal();
    let mut shown = Shown::default();
    let tab = RenderMsg::Key(ComposerKey::Char('\t'));
    apply(&mut terminal, &mut shown, tab).unwrap();
    assert_eq!(terminal.composer().text(), "    ");
}

#[test]
fn decisions_name_the_other_device_and_the_way_back() {
    let text = |decision, by| {
        let view = planned(Some((decision, by)));
        decided_text(&view, &view.plans.all[0], Some(OWN), &[])
    };
    assert_eq!(text(HERE, OWN), None, "the work speaks for itself");
    assert_eq!(
        text(HERE, OTHER).as_deref(),
        Some("Plan accepted on another device. Started here.")
    );
    assert_eq!(
        text(PlanDecision::Rejected, OWN).as_deref(),
        Some("Plan put aside. Type /plan answer to choose again.")
    );
    let late = PlanRefusal::Decided {
        outcome: PlanOutcome::Rejected,
        by: Some(Actor::Device(OTHER)),
    };
    assert_eq!(
        refusal_text(late, Some(OWN), &[]),
        "Already put aside on another device. You can still accept the plan. Type /plan answer to choose again."
    );
    assert_eq!(
        refusal_text(PlanRefusal::LaneNotEmpty, Some(OWN), &[]),
        "Remove the queued message first. Or let it run, then answer again."
    );
}

#[test]
fn an_answer_sent_again_names_the_same_leaf() {
    let mut view = planned(Some((HERE, OWN)));
    let later = client_state::re_exports::TurnId::from_bytes([50; 16]);
    view.active_leaf = Some(later);
    let plan = Arc::clone(&view.plans.all[0]);
    assert_eq!(answered_leaf(&view, &plan, PlanChoice::Fresh), Some(TURN));
    assert_eq!(answered_leaf(&view, &plan, PlanChoice::Aside), Some(later));
}

#[test]
fn plain_output_says_once_how_to_answer() {
    let mut sink = PlainSink::new();
    let view = planned(None);
    let lines = sink.lines(Some(&view));
    let asks = lines
        .iter()
        .filter(|line| line.starts_with("Plan ready for you"));
    assert_eq!(asks.count(), 1, "{lines:?}");
    assert!(lines.iter().any(|line| line.contains("--start here|fresh")));
    assert!(sink.lines(Some(&view)).is_empty());
}
