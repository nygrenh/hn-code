//! The rules for context roots: where one is made, what it covers, which may be selected.
use crate::prelude::*;

use std::num::NonZeroU32;

use crate::{
    Anchor, ContextRoot, ContextRootSelected, RootPlace, RootSeed, SessionState, failure::violated,
};

/// Rounds a summary must cover beyond the root before it. A plan may cover the same.
const SUMMARY_PROGRESS: u64 = 1;

/// Checks a root made here. The follow-up check already tied a plan root to its turn.
pub(super) fn check_created(state: &SessionState, root: &ContextRoot) -> Result<(), Error> {
    let tree = state.tree();
    let head = &root.head;
    if tree.root(head.id).is_some() {
        return Err(violated(ValidationRule::DuplicateRoot));
    }
    let turn = tree
        .turn(head.place.turn())
        .ok_or_else(|| violated(ValidationRule::InvalidRootPlace))?;
    let (in_effect, progress) = match root.seed {
        RootSeed::Summary { .. } => {
            check_place(state, head.place)?;
            (turn.exit.root, SUMMARY_PROGRESS)
        }
        RootSeed::Plan(_) => {
            let parent = turn.parent_turn_id.and_then(|parent| tree.turn(parent));
            if head.place.before_round() != Some(NonZeroU32::MIN) {
                return Err(violated(ValidationRule::InvalidRootPlace));
            }
            if parent.map(|parent| Anchor::Turn(parent.turn_id)) != Some(head.anchor) {
                return Err(violated(ValidationRule::InvalidRootAnchor));
            }
            (parent.and_then(|parent| parent.exit.root), 0)
        }
    };
    if head.previous != in_effect {
        return Err(violated(ValidationRule::PreviousRootMismatch));
    }
    tree.check_anchor(head, progress)?;
    if let Some(plan) = carried(root)
        && !tree.carries_plan(head.anchor.turn(), plan)
    {
        return Err(violated(ValidationRule::PlanMismatch));
    }
    tree.check_kept(head.anchor, root.kept.as_slice())
}

/// The accepted plan a summary passes on.
const fn carried(root: &ContextRoot) -> Option<id_base::PlanId> {
    match root.seed {
        RootSeed::Summary { carried_plan, .. } => carried_plan,
        RootSeed::Plan(_) => None,
    }
}

/// A summary is made between rounds of the running turn, or after the idle active leaf.
fn check_place(state: &SessionState, place: RootPlace) -> Result<(), Error> {
    let valid = match place {
        RootPlace::AfterTurn(turn) => {
            state.running().is_none() && state.tree().active_leaf() == Some(turn)
        }
        RootPlace::BeforeRound { turn, round } => state
            .running()
            .is_some_and(|running| running.turn_id() == turn && running.may_open(round.get())),
    };
    if valid {
        Ok(())
    } else {
        Err(violated(ValidationRule::InvalidRootPlace))
    }
}

pub(super) fn check_selected(
    state: &SessionState,
    event: &ContextRootSelected,
) -> Result<(), Error> {
    let tree = state.tree();
    let turn = tree
        .active_leaf()
        .filter(|leaf| *leaf == event.turn_id && state.running().is_none())
        .and_then(|leaf| tree.turn(leaf))
        .ok_or_else(|| violated(ValidationRule::NotIdleLeaf))?;
    let starts = tree.selected_start(turn, event.start.root)?;
    if starts.exit != event.start {
        return Err(violated(ValidationRule::ContextStartMismatch));
    }
    Ok(())
}
