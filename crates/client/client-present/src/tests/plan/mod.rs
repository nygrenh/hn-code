//! What is said about a plan, for every place it can stand and every refusal.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{DeviceId, ItemId, MasterId, SessionId, ToolCallId, TurnId};
use client_state::view::{
    Actor, Mode, Permission, PlanAnswer, PlanDecision, PlanDecisionView, PlanOutcome, PlanRefusal,
    PlanStart, PlanView, PlansView, ProjectionState, Q, SessionPermissions, SessionStatus,
    SessionView, SummariesView, SyncState, TitleSource, TokenBasis, TurnFinish, TurnOrigin,
    TurnOutcome, TurnState, TurnView, UsageFreshness, UsageLevel, UsageView,
};
use id_base::{ContextRootId, PlanId};
use time_base::Timestamp;

use super::context::{unknown_window, usage};
use crate::{
    PlanChoice, plan_heading, plan_mode_effect, plan_refusal, plan_status, work_line, work_start,
};

fn at() -> Timestamp {
    Timestamp::from_unix_millis(0).expect("the epoch")
}

pub(super) fn turn(id: u8, parent: Option<u8>) -> TurnView {
    TurnView {
        id: TurnId::from_bytes([id; 16]),
        item_id: ItemId::from_bytes([id; 16]),
        parent: parent.map(|parent| TurnId::from_bytes([parent; 16])),
        supersedes: None,
        origin: TurnOrigin::New,
        profile: None,
        provider_kind: String::from("test"),
        model: String::from("test"),
        mode: Mode::Plan,
        submitted_by: Actor::Master,
        started_at: at(),
        state: TurnState::Finished(TurnFinish {
            outcome: TurnOutcome::Completed,
            cut: None,
            failure_class: None,
            message: None,
            provider_detail: None,
            stop_item: None,
            effects: None,
            interrupt_reason: None,
            cleanup_incomplete: false,
            rounds: 1,
            active_ms: 0,
            wall_ms: 0,
            changes: None,
            at: at(),
        }),
        usage: UsageView::default(),
        rounds: Vec::new(),
        entries: Vec::new(),
        plan: None,
        context_root: None,
        began_with: None,
        live_children: std::collections::BTreeMap::new(),
    }
}

fn plan(id: u8, on: u8, revises: Option<u8>, version: u32) -> PlanView {
    PlanView {
        id: PlanId::from_bytes([id; 16]),
        turn: TurnId::from_bytes([on; 16]),
        call: ToolCallId::from_bytes([id; 16]),
        revises: revises.map(|plan| PlanId::from_bytes([plan; 16])),
        version,
        title: String::from("Add retry"),
        body: String::from("1. Do it."),
        proposed_at: at(),
        decision: None,
        carried_by: Vec::new(),
    }
}

pub(super) fn view(turns: Vec<TurnView>, plans: Vec<PlanView>) -> SessionView {
    SessionView {
        session: Q::new(
            MasterId::from_bytes([7; 32]),
            SessionId::from_bytes([1; 16]),
        ),
        project: None,
        title: String::new(),
        title_source: TitleSource::None,
        mode: Mode::Plan,
        default_profile: None,
        status: SessionStatus::Idle,
        archived: false,
        unavailable: false,
        head_seq: 0,
        server_head_seq: 0,
        server_pending_approvals: 0,
        oldest_approval: None,
        pending_approval_index: std::collections::BTreeMap::new(),
        sync: SyncState::Live,
        ahead: None,
        projection: ProjectionState::Current,
        active_leaf: turns.last().map(|turn| turn.id),
        active_path: turns.iter().map(|turn| turn.id).collect(),
        turns: turns.into_iter().map(Arc::new).collect(),
        kept_records: Vec::new(),
        summaries: SummariesView::default(),
        choices: Default::default(),
        plans: PlansView {
            all: plans.into_iter().map(Arc::new).collect(),
            waiting: None,
        },
        scratch_root: None,
        context: None,
        workspace_actions: Vec::new(),
    }
}

fn decided(decision: PlanDecision) -> Option<PlanDecisionView> {
    Some(PlanDecisionView {
        decision,
        by: Actor::Device(DeviceId::from_bytes([9; 32])),
        leaf: TurnId::from_bytes([1; 16]),
        seq: 5,
        at: at(),
    })
}

fn accepted(start: PlanStart, item: u8) -> Option<PlanDecisionView> {
    decided(PlanDecision::Accepted {
        start,
        item: ItemId::from_bytes([item; 16]),
    })
}

fn said(view: &SessionView, other: Option<&str>) -> Vec<String> {
    let plans = view.plans.all.iter();
    plans.map(|plan| plan_status(view, plan, other)).collect()
}

#[test]
fn each_standing_has_its_words() {
    let mut proposal = plan(1, 1, None, 1);
    let waiting = view(vec![turn(1, None)], vec![proposal.clone()]);
    assert_eq!(said(&waiting, None), ["Plan ready for you"]);

    let mut running = turn(1, None);
    running.state = TurnState::Running {
        ahead: None,
        since: at(),
        phase: None,
        round: 1,
    };
    let running = view(vec![running], vec![proposal.clone()]);
    assert_eq!(
        said(&running, None),
        ["You can answer when this response is done"]
    );

    proposal.decision = accepted(PlanStart::Continue, 2);
    let here = view(vec![turn(1, None)], vec![proposal.clone()]);
    assert_eq!(said(&here, None), ["Plan accepted. Started here."]);
    assert_eq!(
        said(&here, Some("Laptop")),
        ["Plan accepted on Laptop. Started here."]
    );
    proposal.decision = accepted(PlanStart::Fresh, 2);
    let fresh = view(vec![turn(1, None)], vec![proposal.clone()]);
    assert_eq!(said(&fresh, None), ["Plan accepted. Started fresh."]);
    proposal.decision = decided(PlanDecision::Rejected);
    let aside = view(vec![turn(1, None)], vec![proposal]);
    assert_eq!(said(&aside, None), ["Plan put aside"]);
}

#[test]
fn a_replaced_plan_names_its_revision_only() {
    let turns = || vec![turn(1, None), turn(2, Some(1))];
    let revised = view(turns(), vec![plan(1, 1, None, 1), plan(2, 2, Some(1), 2)]);
    assert_eq!(
        said(&revised, None),
        ["Replaced by version 2", "Plan ready for you"]
    );
    let unrelated = view(turns(), vec![plan(1, 1, None, 1), plan(2, 2, None, 1)]);
    assert_eq!(
        said(&unrelated, None),
        ["Replaced by a newer plan", "Plan ready for you"]
    );
}

#[test]
fn a_retry_still_tells_how_the_work_started() {
    let mut proposal = plan(1, 1, None, 1);
    proposal.decision = accepted(PlanStart::Fresh, 9);
    let mut work = turn(2, Some(1));
    work.plan = Some(proposal.id);
    work.context_root = Some(ContextRootId::from_bytes([4; 16]));
    let shown = view(vec![turn(1, None), work.clone()], vec![proposal.clone()]);
    assert_eq!(work_start(&shown, &work), Some(PlanStart::Fresh));
    work.context_root = None;
    let shown = view(vec![turn(1, None), work.clone()], vec![proposal]);
    assert_eq!(work_start(&shown, &work), Some(PlanStart::Continue));
    assert_eq!(work_start(&shown, &turn(1, None)), None);
    assert_ne!(work_line(PlanStart::Fresh), work_line(PlanStart::Continue));
}

#[test]
fn the_answers_say_what_they_do() {
    let now = usage(53_000, UsageLevel::Plenty, TokenBasis::Adjusted);
    let here = |usage| PlanChoice::Here.effect(usage);
    assert_eq!(
        here(Some((&now, UsageFreshness::Current))),
        "keeps this conversation. 41% of the model's space is used."
    );
    assert_eq!(
        here(Some((&now, UsageFreshness::Stale))),
        "keeps this conversation."
    );
    let unknown = unknown_window(52_000);
    let unknown = here(Some((&unknown, UsageFreshness::Current)));
    assert_eq!(
        unknown,
        "keeps this conversation. About 52k tokens are used."
    );
    assert_eq!(
        plan_mode_effect(Some(SessionPermissions {
            edit: Permission::Ask,
            run_commands: Permission::Ask,
            other_rules: false,
        })),
        "Both switch to \"Do the work\". Each edit and command asks first."
    );
    assert_eq!(plan_heading(1), "Plan");
    assert_eq!(plan_heading(2), "Plan, version 2");
}

#[test]
fn a_blank_note_is_not_sent() {
    assert_eq!(
        PlanChoice::Fresh.answer(" \n"),
        PlanAnswer::Accept {
            start: PlanStart::Fresh,
            note: None
        }
    );
    assert_eq!(
        PlanChoice::Here.answer(" keep the tests "),
        PlanAnswer::Accept {
            start: PlanStart::Continue,
            note: Some(String::from("keep the tests"))
        }
    );
    assert_eq!(PlanChoice::Aside.answer("unused"), PlanAnswer::Reject);
}

#[test]
fn each_refusal_says_why_and_what_to_do() {
    let decided = |outcome| PlanRefusal::Decided { outcome, by: None };
    for (refusal, headline) in [
        (decided(PlanOutcome::Accepted), "Already accepted on Laptop"),
        (
            decided(PlanOutcome::Rejected),
            "Already put aside on Laptop",
        ),
        (
            PlanRefusal::Superseded,
            "A newer version of this plan exists",
        ),
        (
            PlanRefusal::LeafMoved,
            "The conversation has changed since this plan was shown",
        ),
        (
            PlanRefusal::TurnRunning,
            "Wait until the current response is done",
        ),
        (PlanRefusal::LaneNotEmpty, "Remove the queued message first"),
    ] {
        let said = plan_refusal(refusal, Some("Laptop"));
        assert_eq!(said.headline, headline);
        assert!(said.detail.is_some_and(|detail| !detail.is_empty()));
    }
}
