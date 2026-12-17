//! The turn tree: siblings, children and paths, for branch navigation (S3-1 §2.6).
//!
//! The active branch is shared state set by the master; any other path is
//! browsed client-locally and read-only (D9.7).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::HashMap;

use id_base::TurnId;

use super::{SessionView, TurnView};

/// Where a turn sits among the turns that share its parent.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct BranchPosition {
    /// Zero-based index in start order.
    pub index: usize,
    /// How many siblings there are, the turn included.
    pub count: usize,
}

impl SessionView {
    /// Turns whose parent is `parent` (`None` for roots), in start order.
    pub fn children(&self, parent: Option<TurnId>) -> impl Iterator<Item = &TurnView> {
        self.turns
            .iter()
            .map(AsRef::as_ref)
            .filter(move |turn| turn.parent == parent)
    }

    /// `turn` and the turns that share its parent, in start order.
    pub fn siblings(&self, turn: TurnId) -> Vec<&TurnView> {
        self.turn(turn)
            .map_or_else(Vec::new, |found| self.children(found.parent).collect())
    }

    /// `turn`'s place among its siblings, for "2 / 3" navigation.
    pub fn branch_position(&self, turn: TurnId) -> Option<BranchPosition> {
        let siblings = self.siblings(turn);
        let index = siblings.iter().position(|sibling| sibling.id == turn)?;
        Some(BranchPosition {
            index,
            count: siblings.len(),
        })
    }

    /// [`Self::branch_position`] of every turn, in one pass.
    pub fn branch_positions(&self) -> HashMap<TurnId, BranchPosition> {
        let mut counts: HashMap<Option<TurnId>, usize> = HashMap::new();
        let indexed: Vec<_> = self
            .turns
            .iter()
            .map(|turn| {
                let count = counts.entry(turn.parent).or_default();
                let index = *count;
                *count += 1;
                (turn.id, turn.parent, index)
            })
            .collect();
        indexed
            .into_iter()
            .map(|(id, parent, index)| {
                let count = counts.get(&parent).copied().unwrap_or_default();
                (id, BranchPosition { index, count })
            })
            .collect()
    }

    /// The path from the root to `leaf`; empty when `leaf` is unknown.
    ///
    /// Parents always start before their children, so the walk is bounded by
    /// the number of turns.
    pub fn path_to(&self, leaf: TurnId) -> Vec<TurnId> {
        let index: HashMap<TurnId, &TurnView> = self
            .turns
            .iter()
            .map(|turn| (turn.id, turn.as_ref()))
            .collect();
        let mut path = Vec::new();
        let mut current = index.get(&leaf).map(|turn| turn.id);
        while let Some(id) = current {
            if path.len() > self.turns.len() {
                return Vec::new();
            }
            path.push(id);
            current = index.get(&id).and_then(|turn| turn.parent);
        }
        path.reverse();
        path
    }

    /// The leaf reached from `turn` by always taking the newest child: what
    /// switching to `turn`'s branch should select as the active leaf.
    pub fn newest_leaf_from(&self, turn: TurnId) -> Option<TurnId> {
        let mut current = self.turn(turn)?.id;
        for _ in 0..self.turns.len() {
            match self.children(Some(current)).last() {
                Some(child) => current = child.id,
                None => return Some(current),
            }
        }
        Some(current)
    }

    /// Whether `turn` lies on the active branch.
    pub fn is_on_active_path(&self, turn: TurnId) -> bool {
        self.active_path.contains(&turn)
    }

    /// Turns without children, in start order.
    pub fn leaves(&self) -> impl Iterator<Item = &TurnView> {
        self.turns
            .iter()
            .map(AsRef::as_ref)
            .filter(|turn| !self.turns.iter().any(|child| child.parent == Some(turn.id)))
    }
}
