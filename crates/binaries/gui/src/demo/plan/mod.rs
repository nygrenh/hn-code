//! A sample session in "Plan first", at each stage a plan can reach.
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{ProfileId, SessionId, ToolCallId};
use client_state::view::{
    Actor, BlockKind, BlockState, ContextUsage, Mode, PlanDecision, PlanDecisionView, PlanStart,
    PlanView, PlansView, Q, SessionStatus, SessionView, SummaryHold, TokenBasis, TurnFinish,
    TurnOutcome, TurnState, UsageLevel, UsageParts, UsageWindow, WindowSource,
};
use id_base::{ContextRootId, PlanId};

use super::transcript::{block, transcript, turn, user};
use super::{at, id, text};

/// How far a plan got.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Stage {
    /// The turn that proposed it still runs.
    Proposing,
    /// It waits for an answer.
    Waiting,
    /// A second version waits; the first is replaced.
    Revised,
    /// Work on it started this way, with this note.
    Accepted(PlanStart, &'static str),
    /// It was put aside.
    Aside,
}

/// The sample plan's text.
pub(crate) const PLAN: &str = "Uploads fail for good on the first lost connection. This retries \
them.\n\n1. Add `RetryPolicy` to `upload/client.rs` with a limit and a growing pause.\n2. Retry only \
on lost connections and `503`, never on `4xx`.\n3. Test with a server that fails twice.\n\n**Not \
part of this:** resuming a half-sent file.";

pub(super) fn finished() -> Result<TurnState, Error> {
    Ok(TurnState::Finished(TurnFinish {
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
        active_ms: 9_000,
        wall_ms: 9_000,
        changes: None,
        at: at(-2)?,
    }))
}

pub(crate) const fn plan_id(n: u8) -> PlanId {
    PlanId::from_bytes([n; 16])
}

/// `body` proposed in a session that reached `stage`, decided by `by`.
pub(crate) fn planned(
    session: Q<SessionId>,
    stage: Stage,
    by: Actor,
    body: &str,
) -> Result<SessionView, Error> {
    let said = |n, words: &str| {
        let state = BlockState::Completed {
            content: text(words),
            partial: false,
        };
        block(n, BlockKind::Text, 1, state)
    };
    let mut first = turn(
        1,
        None,
        finished()?,
        vec![
            user(1, "Uploads should survive a lost connection.", -6)?,
            said(1, "I read the upload client and wrote a plan."),
        ],
    )?;
    first.mode = Mode::Plan;
    let mut turns = vec![first];
    let decided = |decision, leaf| -> Result<PlanDecisionView, Error> {
        Ok(PlanDecisionView {
            decision,
            by,
            leaf,
            seq: 6,
            at: at(-1)?,
        })
    };
    let on = turns.first().map(|turn| turn.id);
    let on = on.ok_or_else(|| gui_err!(LocalState, "the sample has no turn"))?;
    let mut first_plan = PlanView {
        id: plan_id(1),
        turn: on,
        call: ToolCallId::from_bytes(id(7, 90)),
        revises: None,
        version: 1,
        title: "Add retry to the upload client".into(),
        body: body.into(),
        proposed_at: at(-3)?,
        decision: None,
        carried_by: Vec::new(),
    };
    let mut plans = Vec::new();
    match stage {
        Stage::Proposing => {
            if let Some(turn) = turns.first_mut() {
                turn.state = TurnState::Running {
                    ahead: None,
                    since: at(-3)?,
                    phase: None,
                    round: 1,
                };
            }
        }
        Stage::Waiting => {}
        Stage::Aside => first_plan.decision = Some(decided(PlanDecision::Rejected, on)?),
        Stage::Revised => {
            let mut second = turn(
                2,
                Some(1),
                finished()?,
                vec![
                    user(2, "Also cover downloads.", -2)?,
                    said(2, "The second version covers both."),
                ],
            )?;
            second.mode = Mode::Plan;
            plans.push(PlanView {
                id: plan_id(2),
                turn: second.id,
                revises: Some(first_plan.id),
                version: 2,
                title: "Add retry to uploads and downloads".into(),
                ..first_plan.clone()
            });
            turns.push(second);
        }
        Stage::Accepted(start, note) => {
            let mut work = turn(
                2,
                Some(1),
                finished()?,
                vec![
                    user(2, note, -1)?,
                    said(2, "Uploads now retry. All tests pass."),
                ],
            )?;
            work.plan = Some(first_plan.id);
            work.context_root =
                (start == PlanStart::Fresh).then(|| ContextRootId::from_bytes([4; 16]));
            let item = work.item_id;
            first_plan.decision = Some(decided(PlanDecision::Accepted { start, item }, on)?);
            first_plan.carried_by.push(work.id);
            turns.push(work);
        }
    }
    plans.insert(0, first_plan);
    let mut view = transcript(session)?;
    view.mode = Mode::Plan;
    view.status = if stage == Stage::Proposing {
        SessionStatus::Running
    } else {
        SessionStatus::Idle
    };
    view.active_path = turns.iter().map(|turn| turn.id).collect();
    view.active_leaf = view.active_path.last().copied();
    view.turns = turns.into_iter().map(Arc::new).collect();
    view.plans = PlansView {
        all: plans.into_iter().map(Arc::new).collect(),
        waiting: None,
    };
    view.index_approvals();
    let usage = usage(53_000, UsageLevel::Plenty);
    let root = view.turns.last().and_then(|turn| turn.context_root);
    view.context = Some(Box::new(ContextUsage {
        leaf: view.active_leaf,
        root,
        ..usage
    }));
    Ok(view)
}

/// `used` of a window of 128k tokens, 16k of them kept for the reply.
pub(crate) fn usage(used: u64, level: UsageLevel) -> ContextUsage {
    ContextUsage {
        window: UsageWindow::Known {
            tokens: 128_000,
            source: WindowSource::Catalogue,
            used_percent: u16::try_from(used * 100 / 128_000).unwrap_or(u16::MAX),
            summary_percent: 76,
        },
        used,
        basis: TokenBasis::Adjusted,
        reply_reserve: 16_000,
        summary_reserve: 14_000,
        hold: SummaryHold::None,
        summary_at: 98_000,
        until_summary: 98_000_u64.saturating_sub(used),
        level,
        cached: Some(47_000),
        parts: UsageParts {
            instructions: 6_000,
            root: 0,
            conversation: used.saturating_sub(15_000),
            latest_results: 9_000,
        },
        input_limit: 112_000,
        head_seq: 9,
        leaf: None,
        root: None,
        profile: ProfileId::from_bytes([8; 16]),
        model: "claude".into(),
    }
}
