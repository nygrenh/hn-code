//! Wording for a proposed plan, the answers to it and the work that follows.
use crate::prelude::*;

use client_state::view::{
    ContextUsage, PendingState, PlanAnswer, PlanDecision, PlanOutcome, PlanRefusal, PlanStanding,
    PlanStart, PlanView, SessionPermissions, SessionView, SyncState, TurnState, TurnView,
    UsageFreshness, UsageWindow,
};

use crate::permissions::asks_first;

/// The three answers, in the order every client offers them. None is preselected.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PlanChoice {
    /// Work in the same conversation.
    Here,
    /// Work from the plan alone.
    Fresh,
    /// Do not carry it out.
    Aside,
}

impl PlanChoice {
    /// All answers.
    pub const ALL: [Self; 3] = [Self::Here, Self::Fresh, Self::Aside];

    /// The button.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Here => "Start here",
            Self::Fresh => "Start fresh",
            Self::Aside => "Not this plan",
        }
    }

    /// What it does, as a sentence after the label.
    pub fn effect(self, usage: Option<(&ContextUsage, UsageFreshness)>) -> String {
        match self {
            Self::Here => match usage.and_then(space_used) {
                Some(space) => format!("keeps this conversation. {space}"),
                None => String::from("keeps this conversation."),
            },
            Self::Fresh => {
                String::from("the model reads only this plan. Your history stays visible.")
            }
            Self::Aside => {
                String::from("puts the plan aside. Nothing starts, and you can still accept it.")
            }
        }
    }

    /// The answer to send. A blank note is no note.
    pub fn answer(self, note: &str) -> PlanAnswer {
        let start = match self {
            Self::Here => PlanStart::Continue,
            Self::Fresh => PlanStart::Fresh,
            Self::Aside => return PlanAnswer::Reject,
        };
        let note = Some(note.trim()).filter(|note| !note.is_empty());
        PlanAnswer::Accept {
            start,
            note: note.map(str::to_owned),
        }
    }
}

/// Only a current value says how full this conversation is.
fn space_used((usage, freshness): (&ContextUsage, UsageFreshness)) -> Option<String> {
    if freshness == UsageFreshness::Stale {
        return None;
    }
    Some(match usage.window {
        UsageWindow::Known { used_percent, .. } => {
            format!("{used_percent}% of the model's space is used.")
        }
        UsageWindow::Unknown { .. } => {
            format!("About {} tokens are used.", crate::tokens(usage.used))
        }
    })
}

/// What both ways to start have in common.
pub fn plan_mode_effect(allowed: Option<SessionPermissions>) -> String {
    format!("Both switch to \"Do the work\". {}", asks_first(allowed))
}

/// `Plan`, or `Plan, version 2` for a revised one.
pub fn plan_heading(version: u32) -> String {
    if version > 1 {
        format!("Plan, version {version}")
    } else {
        String::from("Plan")
    }
}

/// A plan waits for an answer.
pub const fn plan_ready() -> &'static str {
    "Plan ready for you"
}

/// The action that moves to the next approval or plan.
pub const fn next_waiting() -> &'static str {
    "Next waiting for you"
}

/// The message field while a plan waits.
pub const fn plan_hint() -> &'static str {
    "Say what should change in the plan"
}

/// The empty note field.
pub const fn plan_note_hint() -> &'static str {
    "Add a note (optional)"
}

/// How far an answer got on its way.
pub const fn plan_sending(state: &PendingState) -> &'static str {
    match state {
        PendingState::InFlight => "Sending your answer",
        PendingState::Queued => "Answer waiting to send",
        PendingState::Uncertain => "Waiting for confirmation",
        PendingState::Conflict(_) => "The answer conflicts with a newer change",
    }
}

/// The turn that proposed the plan still runs.
pub const fn plan_waits_for_turn() -> &'static str {
    "You can answer when this response is done"
}

/// Unfolds a long plan.
pub const fn plan_show_all() -> &'static str {
    "Show all of the plan"
}

/// Folds a long plan again.
pub const fn plan_show_less() -> &'static str {
    "Show less"
}

/// Follows a plan that was put aside.
pub const fn plan_still_open() -> &'static str {
    "You can still accept it."
}

/// Where `plan` stands on the active branch. `other` names the device that decided, when it is
/// not this one.
pub fn plan_status(view: &SessionView, plan: &PlanView, other: Option<&str>) -> String {
    let on = other.map_or_else(String::new, |device| format!(" on {device}"));
    match view.plan_standing(plan.id) {
        None => String::from("Belongs to another version of the conversation"),
        Some(PlanStanding::Proposed) if turn_running(view) => plan_waits_for_turn().to_owned(),
        Some(PlanStanding::Proposed) => plan_ready().to_owned(),
        Some(PlanStanding::Accepted) => match plan_start(view, plan) {
            Some(PlanStart::Continue) => format!("Plan accepted{on}. Started here."),
            Some(PlanStart::Fresh) => format!("Plan accepted{on}. Started fresh."),
            Some(PlanStart::Unknown(_)) | None => format!("Plan accepted{on}."),
        },
        Some(PlanStanding::Rejected) => format!("Plan put aside{on}"),
        Some(PlanStanding::Superseded { by }) => match view.plans.get(by) {
            Some(newer) if is_revision(view, newer, plan) => {
                format!("Replaced by version {}", newer.version)
            }
            Some(_) | None => String::from("Replaced by a newer plan"),
        },
    }
}

/// The plan that waits for an answer now.
pub fn plan_waiting(view: &SessionView) -> Option<&PlanView> {
    // While old events still arrive, a plan may look open that was decided long ago.
    let replaying = view.sync == SyncState::CatchingUp
        && (view.ahead.is_some() || view.head_seq < view.server_head_seq);
    if replaying || turn_running(view) {
        return None;
    }
    view.current_plan()
        .filter(|plan| view.plan_standing(plan.id) == Some(PlanStanding::Proposed))
}

/// This device's answer was taken.
pub const fn plan_decided(decision: PlanDecision) -> &'static str {
    match decision {
        PlanDecision::Accepted { start, .. } => match start {
            PlanStart::Continue => "Plan accepted. Started here.",
            PlanStart::Fresh => "Plan accepted. Started fresh.",
            PlanStart::Unknown(_) => "Plan accepted.",
        },
        PlanDecision::Rejected => "Plan put aside. You can still accept it.",
    }
}

/// Whether a turn of the active branch runs, so no plan can be answered.
pub fn turn_running(view: &SessionView) -> bool {
    view.active_leaf
        .and_then(|leaf| view.turn(leaf))
        .is_some_and(|turn| matches!(turn.state, TurnState::Running { .. }))
}

/// Whether `newer` came from `plan` through revisions.
fn is_revision(view: &SessionView, newer: &PlanView, plan: &PlanView) -> bool {
    let mut at = newer.revises;
    // Versions fall along the chain, so it ends at the first version.
    for _ in 0..newer.version {
        match at {
            Some(id) if id == plan.id => return true,
            Some(id) => at = view.plans.get(id).and_then(|older| older.revises),
            None => return false,
        }
    }
    false
}

/// How the work on `plan` started on this branch, or starts next.
pub fn plan_start(view: &SessionView, plan: &PlanView) -> Option<PlanStart> {
    let mut turns = plan.carried_by.iter().rev();
    if let Some(turn) = turns
        .find(|turn| view.is_on_active_path(**turn))
        .and_then(|turn| view.turn(*turn))
    {
        return work_start(view, turn);
    }
    match plan.decision?.decision {
        PlanDecision::Accepted { start, .. } => Some(start),
        PlanDecision::Rejected => None,
    }
}

/// How a turn that carries out a plan started; `None` for every other turn.
pub fn work_start(view: &SessionView, turn: &TurnView) -> Option<PlanStart> {
    let plan = turn.plan?;
    let decision = view.plans.get(plan).and_then(|plan| plan.decision);
    if let Some(PlanDecision::Accepted { start, item }) = decision.map(|it| it.decision)
        && item == turn.item_id
    {
        return Some(start);
    }
    // A retry has another item. Work that starts on a context root of its own is fresh.
    let before = turn.parent.and_then(|parent| view.turn(parent));
    let inherited = before.and_then(|parent| parent.context_root);
    Some(
        if turn.context_root.is_some() && turn.context_root != inherited {
            PlanStart::Fresh
        } else {
            PlanStart::Continue
        },
    )
}

/// Stands where the user's message would, on a turn that carries out a plan.
pub const fn work_line(start: PlanStart) -> &'static str {
    match start {
        PlanStart::Continue => "Started here from the accepted plan",
        PlanStart::Fresh => "Started fresh from the accepted plan",
        PlanStart::Unknown(_) => "Started from the accepted plan",
    }
}

/// Why an answer was not taken and what to do now. `other` names the device that decided,
/// when it is not this one.
pub fn plan_refusal(refusal: PlanRefusal, other: Option<&str>) -> Wording {
    let on = other.map_or_else(String::new, |device| format!(" on {device}"));
    let (headline, detail) = match refusal {
        PlanRefusal::Decided { outcome, .. } => match outcome {
            PlanOutcome::Accepted => (
                format!("Already accepted{on}"),
                "That answer counts. Yours changed nothing.",
            ),
            PlanOutcome::Rejected => (
                format!("Already put aside{on}"),
                "You can still accept the plan.",
            ),
            PlanOutcome::Unknown(_) => (
                format!("Already answered{on}"),
                "That answer counts. Yours changed nothing.",
            ),
        },
        PlanRefusal::Superseded => (
            String::from("A newer version of this plan exists"),
            "Read and answer the newer one.",
        ),
        PlanRefusal::LeafMoved => (
            String::from("The conversation has changed since this plan was shown"),
            "Check what is new, then answer again.",
        ),
        PlanRefusal::TurnRunning => (
            String::from("Wait until the current response is done"),
            "Then answer again.",
        ),
        PlanRefusal::LaneNotEmpty => (
            String::from("Remove the queued message first"),
            "Or let it run, then answer again.",
        ),
    };
    Wording {
        headline: headline.into(),
        detail: Some(detail.into()),
        next: None,
    }
}
