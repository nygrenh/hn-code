//! Sparse positions within a lane (S3-3 §3.3).
use crate::prelude::*;

use id_base::ItemId;

use crate::{LanePosition, MoveTo};

/// The gap between neighbours on enqueue and renumbering.
const POSITION_GAP: i64 = 1 << 20;

/// Where a moved item goes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Placement {
    /// A free position between its neighbours.
    At(LanePosition),
    /// No integer fits: new positions for the lane's queued items, in the new order.
    Renumber(Vec<(ItemId, LanePosition)>),
}

/// Places `moved` among `others`, the lane's other non-terminal items in position order.
pub(crate) fn place(others: &[&WorkItem], moved: ItemId, to: &MoveTo) -> Result<Placement, Error> {
    let index = insertion_index(others, moved, to)?;
    let previous = index.checked_sub(1).and_then(|index| others.get(index));
    let next = others.get(index);
    let free = match (previous, next) {
        (None, None) => Some(POSITION_GAP),
        (Some(previous), None) => previous.position().get().checked_add(POSITION_GAP),
        (None, Some(next)) => next.position().get().checked_sub(POSITION_GAP),
        (Some(previous), Some(next)) => {
            let low = previous.position().get();
            let gap = next.position().get().checked_sub(low);
            gap.filter(|gap| *gap >= 2)
                .and_then(|gap| low.checked_add(gap / 2))
        }
    };
    Ok(match free {
        Some(position) => Placement::At(LanePosition::new(position)),
        None => Placement::Renumber(renumbered(others, moved, index)),
    })
}

fn insertion_index(others: &[&WorkItem], moved: ItemId, to: &MoveTo) -> Result<usize, Error> {
    match to {
        MoveTo::Tail => Ok(others.len()),
        MoveTo::Head => Ok(others
            .iter()
            .position(|item| item.state() == &ItemState::Queued)
            .unwrap_or(others.len())),
        MoveTo::Before(anchor) => {
            let (index, item) = find_anchor(others, moved, *anchor)?;
            if item.state() != &ItemState::Queued {
                return Err(unusable_anchor(item));
            }
            Ok(index)
        }
        MoveTo::After(anchor) => find_anchor(others, moved, *anchor).map(|(index, _)| index + 1),
    }
}

fn find_anchor<'a>(
    others: &[&'a WorkItem],
    moved: ItemId,
    anchor: ItemId,
) -> Result<(usize, &'a WorkItem), Error> {
    if anchor == moved {
        return Err(work_queue_err!(
            InvalidAnchor {
                anchor,
                state: StateKind::Queued
            },
            "an item cannot anchor its own move"
        ));
    }
    others
        .iter()
        .position(|item| item.id() == anchor)
        .and_then(|index| others.get(index).map(|item| (index, *item)))
        .ok_or_else(|| {
            work_queue_err!(
                AnchorNotInLane { anchor },
                "anchor is not a live item of this lane"
            )
        })
}

fn unusable_anchor(item: &WorkItem) -> Error {
    let state = item.state().kind();
    work_queue_err!(
        InvalidAnchor {
            anchor: item.id(),
            state
        },
        format!("cannot place an item before a {state} item")
    )
}

/// Spaces the queued items out above the executing item, keeping their order.
fn renumbered(others: &[&WorkItem], moved: ItemId, index: usize) -> Vec<(ItemId, LanePosition)> {
    let mut floor = 0_i64;
    let mut order = Vec::with_capacity(others.len() + 1);
    let mut placed = false;
    for (at, item) in others.iter().enumerate() {
        if at == index {
            order.push(moved);
            placed = true;
        }
        if item.state() == &ItemState::Queued {
            order.push(item.id());
        } else {
            floor = floor.max(item.position().get());
        }
    }
    if !placed {
        order.push(moved);
    }
    let mut position = floor;
    order
        .into_iter()
        .map(|id| {
            position = position.saturating_add(POSITION_GAP);
            (id, LanePosition::new(position))
        })
        .collect()
}
