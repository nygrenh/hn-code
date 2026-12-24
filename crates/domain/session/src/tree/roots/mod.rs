//! Context roots on the turn tree: which start a turn gets, and which roots may be made.
use crate::prelude::*;

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
    sync::Arc,
};

use id_base::{ContextRootId, MessageId, PlanId, TurnId};
use work_queue::PlanStart;

use crate::{
    Anchor, AutoHold, ContextStart, KeptMessage, MessagePlace, RootHead, TurnLineage, TurnRecord,
    TurnTree, failure::violated,
};

/// Every root's pointers and every message's place. Clones share the maps.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Roots {
    heads: Arc<BTreeMap<ContextRootId, RootHead>>,
    messages: Arc<BTreeMap<MessageId, MessagePlace>>,
}

/// An accepted plan a new turn carries out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PlanTurn {
    pub(crate) plan: PlanId,
    /// The root its commit creates, when the turn reads only the plan.
    pub(crate) new_root: Option<ContextRootId>,
}

/// What a selection leaves a turn with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SelectedStarts {
    pub(crate) entry: ContextStart,
    pub(crate) exit: ContextStart,
}

impl TurnTree {
    /// Returns the pointers of one context root.
    pub fn root(&self, root: ContextRootId) -> Option<&RootHead> {
        self.roots.heads.get(&root)
    }

    /// What a turn placed at `parent` starts from, with the plan it carries out.
    ///
    /// A replacement starts like the turn it replaces, however that ended. Any other turn
    /// continues from its parent's exit, unless it carries out a plan accepted there for a
    /// fresh start: then it begins with a new root for that plan.
    pub(crate) fn inherited_start(
        &self,
        parent: Option<TurnId>,
        lineage: TurnLineage,
        work: Option<PlanTurn>,
    ) -> Result<(ContextStart, Option<PlanId>), Error> {
        let mismatch = || violated(ValidationRule::ContextStartMismatch);
        let replaced = lineage.supersedes().and_then(|turn| self.turn(turn));
        if let Some(replaced) = replaced {
            return match work {
                None => Ok((replaced.entry, replaced.plan_id)),
                Some(_) => Err(mismatch()),
            };
        }
        let parent = parent.and_then(|parent| self.turn(parent));
        let continued = parent.map_or_else(ContextStart::default, |it| it.exit);
        let Some(PlanTurn { plan, new_root }) = work else {
            return Ok((continued, None));
        };
        let accepted = parent
            .and_then(|parent| self.accepted_start(plan, parent.turn_id))
            .ok_or_else(|| violated(ValidationRule::PlanNotAccepted))?;
        match (accepted, new_root) {
            (PlanStart::Continue, None) => Ok((continued, Some(plan))),
            (PlanStart::Fresh, Some(root)) if self.root(root).is_none() => Ok((
                ContextStart {
                    root: Some(root),
                    hold: AutoHold::None,
                },
                Some(plan),
            )),
            _ => Err(mismatch()),
        }
    }

    /// What selecting `root` after `turn` gives, or why it is refused.
    ///
    /// It may be one the current root replaced, one made in `turn`, or the one `turn` began
    /// with, whose hold comes back too. Going back holds automatic summaries off. When the root `turn` opened with is left
    /// behind, regenerating `turn` does not bring it back either.
    pub(crate) fn selected_start(
        &self,
        turn: &TurnRecord,
        root: Option<ContextRootId>,
    ) -> Result<SelectedStarts, Error> {
        if root == turn.exit.root {
            return Err(violated(ValidationRule::RootAlreadySelected));
        }
        let older = root.is_none_or(|root| self.chain(turn.exit.root).any(|it| it.id == root));
        let began_with = root.is_some() && root == turn.entry.root;
        if let Some(root) = root {
            let head = self
                .root(root)
                .ok_or_else(|| violated(ValidationRule::UnknownRoot))?;
            if !older && !began_with && head.place.turn() != turn.turn_id {
                return Err(violated(ValidationRule::RootOffBranch));
            }
        }
        let hold = match (older, began_with) {
            (true, _) => AutoHold::UntilFull,
            (false, true) => turn.entry.hold,
            (false, false) => AutoHold::None,
        };
        let exit = ContextStart { root, hold };
        let opens = |head: &&RootHead| head.place.opens(turn.turn_id);
        let entry = if let Some(opening) = self.chain(root).find(opens) {
            ContextStart {
                root: Some(opening.id),
                hold: AutoHold::None,
            }
        } else if self
            .chain(turn.entry.root)
            .next()
            .as_ref()
            .is_some_and(opens)
        {
            ContextStart {
                root: self
                    .chain(root)
                    .find(|head| head.place.turn() != turn.turn_id)
                    .map(|head| head.id),
                hold: AutoHold::UntilFull,
            }
        } else {
            turn.entry
        };
        Ok(SelectedStarts { entry, exit })
    }

    /// `root` and those before it, newest first.
    fn chain(&self, root: Option<ContextRootId>) -> impl Iterator<Item = &RootHead> {
        let mut next = root;
        std::iter::from_fn(move || {
            let head = self.root(next?)?;
            next = head.previous;
            Some(head)
        })
    }

    /// Checks what a new root at a turn covers: its anchor lies on the turn's path before
    /// the place, and it covers at least `progress` rounds more than the one before it.
    pub(crate) fn check_anchor(&self, head: &RootHead, progress: u64) -> Result<(), Error> {
        let invalid = || violated(ValidationRule::InvalidRootAnchor);
        let place = head.place;
        let turn = self
            .turn(head.anchor.turn())
            .filter(|turn| self.is_ancestor(turn.turn_id, place.turn()))
            .ok_or_else(invalid)?;
        let round = head.anchor.round().map(NonZeroU32::get);
        if round.is_some_and(|round| round > turn.rounds)
            || (round.is_none() && place.turn() == turn.turn_id && place.before_round().is_some())
        {
            return Err(invalid());
        }
        let before = head
            .previous
            .and_then(|previous| self.root(previous))
            .map_or(0, |previous| self.covered_rounds(previous.anchor));
        if self.covered_rounds(head.anchor) < before.saturating_add(progress) {
            return Err(violated(ValidationRule::RootCoversNothingNew));
        }
        Ok(())
    }

    /// Rounds from the first turn of the branch up to `anchor`.
    fn covered_rounds(&self, anchor: Anchor) -> u64 {
        let mut path = self.ancestry(anchor.turn());
        let last = path.next().map_or(0, |turn| turn.rounds);
        let last = anchor.round().map_or(last, NonZeroU32::get);
        path.map(|turn| u64::from(turn.rounds))
            .fold(u64::from(last), u64::saturating_add)
    }

    /// Checks that `kept` lie in the range `anchor` covers, in order and without repeats.
    /// Only stored messages can be kept, and those hold nothing but what a person wrote.
    pub(crate) fn check_kept(&self, anchor: Anchor, kept: &[KeptMessage]) -> Result<(), Error> {
        let path: BTreeSet<TurnId> = if kept.is_empty() {
            BTreeSet::new()
        } else {
            self.ancestry(anchor.turn())
                .map(|turn| turn.turn_id)
                .collect()
        };
        let mut last = None;
        for kept in kept {
            let covered = self
                .roots
                .messages
                .get(&kept.message)
                .filter(|place| {
                    let whole = place.turn_id != anchor.turn();
                    let within = anchor
                        .round()
                        .is_none_or(|round| place.before_round <= round.get());
                    path.contains(&place.turn_id) && (whole || within)
                })
                .filter(|place| last.is_none_or(|last| place.seq > last))
                .ok_or_else(|| violated(ValidationRule::InvalidKeptMessage))?;
            last = Some(covered.seq);
        }
        Ok(())
    }

    pub(crate) fn insert_root(&mut self, head: RootHead) {
        Arc::make_mut(&mut self.roots.heads).insert(head.id, head);
    }

    pub(crate) fn insert_message(&mut self, place: MessagePlace) {
        Arc::make_mut(&mut self.roots.messages).insert(place.message_id, place);
    }

    /// Checks what stored roots must satisfy: chains end, anchors lie on their turn's
    /// path, and every turn starts from a root of its own branch.
    pub(super) fn check_roots(&self) -> Result<(), Error> {
        let corrupt = |detail| {
            session_err!(
                Corrupt {
                    entity: SessionEntity::ContextRoot,
                    detail
                },
                "stored context roots are inconsistent"
            )
        };
        for head in self.roots.heads.values() {
            if self.turn(head.place.turn()).is_none() {
                return Err(corrupt("place"));
            }
            self.check_anchor_stored(head)
                .then_some(())
                .ok_or_else(|| corrupt("anchor"))?;
            let mut seen = BTreeSet::new();
            let mut next = Some(head.id);
            while let Some(root) = next {
                if !seen.insert(root) {
                    return Err(corrupt("cycle"));
                }
                next = self.root(root).ok_or_else(|| corrupt("previous"))?.previous;
            }
        }
        for turn in self.turns() {
            for root in [turn.entry.root, turn.exit.root].into_iter().flatten() {
                let head = self.root(root).ok_or_else(|| corrupt("start"))?;
                if !self.is_ancestor(head.anchor.turn(), turn.turn_id) {
                    return Err(corrupt("start"));
                }
            }
        }
        Ok(())
    }

    fn check_anchor_stored(&self, head: &RootHead) -> bool {
        let round = head.anchor.round().map(NonZeroU32::get);
        self.turn(head.anchor.turn())
            .is_some_and(|turn| round.is_none_or(|round| round <= turn.rounds))
            && self.is_ancestor(head.anchor.turn(), head.place.turn())
    }
}
