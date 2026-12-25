//! A sample session with a summary, at each stage a summary can reach.
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{ItemId, ProfileId, SessionId};
use client_state::view::{
    Actor, BlockKind, BlockState, ContentView, ContextAnchor, ContextPlace, ContextRootView,
    ContextSeed, CostView, KeptMessageView, Q, SessionStatus, SessionView, SummaryCause,
    SummaryProblem, SummarySpent, SummaryState, SummaryView, TranscriptEntry, TurnPhase, TurnState,
    UsageView,
};
use id_base::{ContextRootId, SummaryId};

use super::plan::{Stage as PlanStage, finished, planned};
use super::transcript::{block, turn, user};
use super::{at, text};

/// How far the summary got.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Stage {
    Running,
    /// It is in use; one more response followed when `true`.
    Written {
        followed: bool,
    },
    Undone,
    Failed(SummaryProblem),
}

/// The sample summary.
pub(crate) const SUMMARY: &str = "## Goal\n\nUploads survive a lost connection.\n\n## Done\n\n- \
`RetryPolicy` in `upload/client.rs`\n- Tests with a server that fails twice\n\n## Next\n\nThe same \
for downloads.";

pub(crate) const RUN: SummaryId = SummaryId::from_bytes([1; 16]);
pub(crate) const ROOT: ContextRootId = ContextRootId::from_bytes([1; 16]);

fn cost(cents: u64) -> UsageView {
    UsageView {
        cost: Some(CostView::from_pico(cents.saturating_mul(10_000_000_000))),
        ..UsageView::default()
    }
}

/// Two or three responses, of which a summary holding `body` covers the first.
pub(crate) fn summarised(
    session: Q<SessionId>,
    stage: &Stage,
    body: ContentView,
) -> Result<SessionView, Error> {
    let said = |n, words: &str| {
        let state = BlockState::Completed {
            content: text(words),
            partial: false,
        };
        block(n, BlockKind::Text, 1, state)
    };
    let asked = [
        (
            "Uploads should survive a lost connection.",
            "Uploads now retry.",
        ),
        ("Also test it.", "The tests pass."),
        ("Now the same for downloads.", "Downloads retry as well."),
    ];
    let more = matches!(stage, Stage::Written { followed: true });
    let mut turns = Vec::new();
    for (n, (question, answer)) in (1_u32..).zip(asked).take(if more { 3 } else { 2 }) {
        let entries = vec![user(n, question, -6)?, said(n, answer)];
        let mut turn = turn(n, n.checked_sub(1).filter(|n| *n > 0), finished()?, entries)?;
        turn.usage = cost(2);
        turns.push(turn);
    }
    let missing = || gui_err!(LocalState, "the sample has too few turns");
    let first = turns.first().ok_or_else(missing)?;
    let kept = first.entries.iter().filter_map(|entry| match entry {
        TranscriptEntry::User(message) => Some(KeptMessageView {
            message: message.message_id,
            kept_bytes: None,
        }),
        _ => None,
    });
    let kept: Vec<_> = kept.collect();
    let anchor = ContextAnchor {
        turn: first.id,
        round: None,
    };
    let place = ContextPlace {
        turn: turns.get(1).ok_or_else(missing)?.id,
        before_round: None,
    };
    let spent = SummarySpent {
        requests: 1,
        usage: cost(3),
        latency_ms: 9_000,
    };
    let state = match stage {
        Stage::Running => SummaryState::STARTED,
        Stage::Failed(problem) => SummaryState::Failed {
            problem: *problem,
            message: None,
            spent,
            at: at(-1)?,
        },
        Stage::Written { .. } | Stage::Undone => SummaryState::Written {
            root: ROOT,
            spent,
            at: at(-1)?,
        },
    };
    let mut view = planned(session, PlanStage::Aside, Actor::Master, "")?;
    view.plans = client_state::view::PlansView::default();
    if matches!(stage, Stage::Written { .. } | Stage::Undone) {
        view.summaries.roots.push(Arc::new(ContextRootView {
            id: ROOT,
            previous: None,
            place,
            anchor,
            seed: ContextSeed::Summary {
                run: RUN,
                text: body,
            },
            plan: None,
            kept,
            at: at(-1)?,
        }));
    }
    if let (Stage::Written { followed }, Some(last)) = (stage, turns.last_mut()) {
        last.context_root = Some(ROOT);
        last.began_with = followed.then_some(ROOT);
    }
    view.summaries.runs.push(Arc::new(SummaryView {
        id: RUN,
        item: ItemId::from_bytes([200; 16]),
        place,
        cause: SummaryCause::Command,
        focus: Some("the retry limits".into()),
        profile: ProfileId::from_bytes([8; 16]),
        provider_kind: "openai".into(),
        model: "gpt-5-mini".into(),
        tokens_before: 99_000,
        by: Actor::Master,
        started_at: at(-1)?,
        state,
    }));
    if *stage == Stage::Running {
        view.status = SessionStatus::Running;
    }
    view.active_path = turns.iter().map(|turn| turn.id).collect();
    view.active_leaf = view.active_path.last().copied();
    view.turns = turns.into_iter().map(Arc::new).collect();
    view.index_approvals();
    if let Some(usage) = view.context.as_mut() {
        usage.leaf = view.active_leaf;
        usage.root = view.turns.last().and_then(|turn| turn.context_root);
    }
    Ok(view)
}

/// The same summary, which `cause` started between two steps of the last response. That one
/// still runs.
pub(crate) fn between_steps(
    session: Q<SessionId>,
    stage: &Stage,
    cause: SummaryCause,
) -> Result<SessionView, Error> {
    let mut view = summarised(session, stage, ContentView::Inline(SUMMARY.into()))?;
    for run in &mut view.summaries.runs {
        let run = Arc::make_mut(run);
        run.cause = cause;
        run.focus = None;
        run.place.before_round = Some(2);
    }
    for root in &mut view.summaries.roots {
        Arc::make_mut(root).place.before_round = Some(2);
    }
    if let Some(turn) = view.turns.last_mut().map(Arc::make_mut) {
        turn.state = TurnState::Running {
            phase: Some(TurnPhase::Streaming),
            ahead: None,
            round: if *stage == Stage::Running { 1 } else { 2 },
            since: at(-1)?,
        };
        if *stage != Stage::Running {
            let state = BlockState::Completed {
                content: text("Downloads come next."),
                partial: false,
            };
            turn.entries.push(block(9, BlockKind::Text, 1, state));
            if let Some(TranscriptEntry::Block(block)) = turn.entries.last_mut() {
                block.round = 2;
            }
        }
    }
    view.status = SessionStatus::Running;
    Ok(view)
}
