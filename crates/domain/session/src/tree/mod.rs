//! The turn tree carried in event payloads, and the active path (S3-3 §5.1).
use crate::prelude::*;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use id_base::{ContextRootId, ItemId, TurnId};

use crate::{ModelChoice, TurnRecord, TurnState};

pub(crate) use roots::PlanTurn;

mod plans;
mod roots;

text_enum!(
    /// `turns.origin`.
    TurnOrigin, "turn_origin" {
        /// A plain turn.
        New = "new",
        /// Regenerates a turn.
        Regenerate = "regenerate",
        /// Edits a turn's message.
        Edit = "edit",
        /// Retries an item's turn.
        Retry = "retry",
    }
);

/// Every turn of the session plus the shared active leaf.
///
/// Clones share the maps until a turn changes, so a tool fact never copies history.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TurnTree {
    turns: Arc<BTreeMap<TurnId, TurnRecord>>,
    by_item: Arc<BTreeMap<ItemId, TurnId>>,
    active_leaf: Option<TurnId>,
    roots: roots::Roots,
    plans: plans::Plans,
}

impl TurnTree {
    /// Returns one turn.
    pub fn turn(&self, turn: TurnId) -> Option<&TurnRecord> {
        self.turns.get(&turn)
    }

    /// Returns the turn of a claimed item.
    pub fn turn_of_item(&self, item: ItemId) -> Option<&TurnRecord> {
        self.by_item
            .get(&item)
            .and_then(|turn| self.turns.get(turn))
    }

    /// Whether `ancestor` lies on the actual ancestry path from `leaf`, inclusive.
    pub fn is_ancestor(&self, ancestor: TurnId, leaf: TurnId) -> bool {
        self.ancestry(leaf).any(|turn| turn.turn_id == ancestor)
    }

    /// `leaf` and its ancestors, newest first.
    fn ancestry(&self, leaf: TurnId) -> impl Iterator<Item = &TurnRecord> {
        let mut next = Some(leaf);
        std::iter::from_fn(move || {
            let turn = self.turns.get(&next?)?;
            next = turn.parent_turn_id;
            Some(turn)
        })
    }

    /// Returns the model that answered last on the branch of `leaf`: the newest one that read it.
    pub fn last_reader(&self, leaf: TurnId) -> Option<ModelChoice> {
        self.ancestry(leaf)
            .filter(|turn| turn.answered)
            .find_map(TurnRecord::choice)
    }

    /// Whether `model` refused the conversation up to `leaf`, read from `root`, for its size when a
    /// turn went on from there.
    pub fn was_refused(
        &self,
        leaf: TurnId,
        root: Option<ContextRootId>,
        model: &ModelChoice,
    ) -> bool {
        self.turns().any(|turn| turn.refused(leaf, root, model))
    }

    /// Returns every turn by id.
    pub fn turns(&self) -> impl Iterator<Item = &TurnRecord> {
        self.turns.values()
    }

    /// Returns the shared active leaf.
    pub const fn active_leaf(&self) -> Option<TurnId> {
        self.active_leaf
    }

    /// Returns the path from `leaf` towards its root, newest first, cut at `max_turns`.
    ///
    /// Only `parent_turn_id` decides the path; `supersedes` is display metadata.
    pub fn path_from(&self, leaf: TurnId, max_turns: usize) -> Vec<TurnId> {
        self.ancestry(leaf)
            .take(max_turns)
            .map(|turn| turn.turn_id)
            .collect()
    }

    /// Returns the active branch from its root to the active leaf.
    pub fn active_path(&self) -> Vec<TurnId> {
        let mut path = self
            .active_leaf
            .map_or_else(Vec::new, |leaf| self.path_from(leaf, self.turns.len()));
        path.reverse();
        path
    }

    /// Returns `turn` and its siblings in start order, for "2/3" navigation.
    pub fn siblings(&self, turn: TurnId) -> Vec<TurnId> {
        let Some(parent) = self.turns.get(&turn).map(|node| node.parent_turn_id) else {
            return Vec::new();
        };
        let mut siblings: Vec<_> = self
            .turns
            .values()
            .filter(|node| node.parent_turn_id == parent)
            .collect();
        siblings.sort_by_key(|node| node.started_seq);
        siblings.iter().map(|node| node.turn_id).collect()
    }

    pub(crate) fn insert(&mut self, turn: TurnRecord) {
        Arc::make_mut(&mut self.by_item).insert(turn.item_id, turn.turn_id);
        Arc::make_mut(&mut self.turns).insert(turn.turn_id, turn);
    }

    pub(crate) fn turn_mut(&mut self, turn: TurnId) -> Option<&mut TurnRecord> {
        Arc::make_mut(&mut self.turns).get_mut(&turn)
    }

    pub(crate) fn set_active_leaf(&mut self, leaf: Option<TurnId>) {
        self.active_leaf = leaf;
    }

    /// Checks what a stored tree must satisfy: parents exist, depths follow
    /// them, context roots lie on their branch, and plans name stored turns.
    pub(crate) fn check_links(&self) -> Result<(), Error> {
        let corrupt = |detail| {
            session_err!(
                Corrupt {
                    entity: SessionEntity::Turn,
                    detail
                },
                "stored turn tree is inconsistent"
            )
        };
        let mut items = BTreeSet::new();
        for turn in self.turns.values() {
            if !items.insert(turn.item_id) {
                return Err(corrupt("item"));
            }

            let mut path = BTreeSet::new();
            let mut next = Some(turn.turn_id);
            while let Some(turn_id) = next {
                if !path.insert(turn_id) {
                    return Err(corrupt("cycle"));
                }
                next = self
                    .turns
                    .get(&turn_id)
                    .ok_or_else(|| corrupt("parent"))?
                    .parent_turn_id;
            }

            let depth = match turn.parent_turn_id {
                None => 0,
                Some(parent) => self
                    .turns
                    .get(&parent)
                    .ok_or_else(|| corrupt("parent"))?
                    .depth
                    .checked_add(1)
                    .ok_or_else(|| corrupt("depth"))?,
            };
            if depth != turn.depth {
                return Err(corrupt("depth"));
            }
        }
        if self
            .active_leaf
            .is_some_and(|leaf| !self.turns.contains_key(&leaf))
        {
            return Err(corrupt("active_leaf"));
        }
        let running = self
            .turns
            .values()
            .filter(|turn| turn.state == TurnState::Running)
            .count();
        if running > 1 {
            return Err(corrupt("state"));
        }
        self.check_roots()?;
        self.check_plans()
    }
}
