//! Claiming a turn: parent resolution and the claim transaction (S3-1 §2.6).
use crate::prelude::*;

use std::num::NonZeroU32;

use event_records::{BoundedText, BoundedVec, BranchCause};
use id_base::{ItemId, PlanId, ProfileId, TurnId};
use time_base::Timestamp;
use work_queue::{
    Actor, Attribution, CarryOutPlan, FailureClass, FinishOutcome, ItemPayload, PlanNote,
    PlanStart, TurnMessage, TurnPayload, WorkItem,
};

use crate::{
    ActiveBranchSet, Anchor, ContextRoot, ContextRootCreated, ContextStart, IdSource, PlanConflict,
    PlannedCommit, ResolvedMessage, RootHead, RootPlace, RootSeed, Session, SteerDelivered,
    TurnEnd, TurnFinished, TurnLineage, TurnStarted, UserMessage, convert::queue_error,
    tree::PlanTurn,
};

/// Where a claimed turn goes in the tree.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TurnPlacement {
    /// The parent.
    pub parent: Option<TurnId>,
    /// Why it exists.
    pub lineage: TurnLineage,
    /// Whether it leaves the active leaf, so the claim also writes `ActiveBranchSet`.
    pub branch_start: bool,
    /// What its first request starts from.
    pub start: ContextStart,
    /// The accepted plan it carries out.
    pub plan_id: Option<PlanId>,
}

/// Where a claimed turn's message comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MessageSource<'a> {
    /// The item's payload.
    Payload(&'a TurnMessage),
    /// The stored user message of this turn (`SessionDb::user_message`), for regenerate.
    OriginalOf(TurnId),
    /// What the user added when accepting a plan. Without it the message is empty.
    PlanNote(Option<&'a PlanNote>),
}

/// The profile a claim resolved through the catalog.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelChoice {
    /// The profile.
    pub profile_id: ProfileId,
    /// Its provider kind.
    pub provider_kind: BoundedText<32>,
    /// Its model.
    pub model: BoundedText<128>,
}

/// What the actor resolved before claiming a turn item.
#[derive(Clone, Debug)]
pub struct TurnClaim {
    /// The head of the turn lane.
    pub item: ItemId,
    /// The resolved model; `None` fails the turn `no_profile` inside this claim.
    pub model: Option<ModelChoice>,
    /// The message with its blobs resolved.
    pub message: ResolvedMessage,
    /// When.
    pub at: Timestamp,
}

impl Session {
    /// Resolves parent and lineage at claim time.
    ///
    /// A plain turn continues the active leaf. Regenerate, edit and retry take the parent
    /// of the turn they replace, and supersede it. A retried item is `Retry` whatever kind
    /// it repeats, naming the turn the retried item ran; when the original ran no turn,
    /// the retry is placed as its own kind. A turn that replaces another also starts from the
    /// same context and plan; a plain turn continues from the leaf's context. A turn that
    /// carries out a plan continues the leaf too, and a fresh start mints its root id.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] for a replaced turn that does not exist,
    /// [`ErrorKind::Conflict`] with [`PlanConflict::LeafMoved`] when a plan was not accepted
    /// for this leaf and start, [`ErrorKind::InvalidValue`] for an item that does not start
    /// a turn, and the errors of `ids`.
    pub fn placement(
        &self,
        item: &WorkItem,
        ids: &mut dyn IdSource,
    ) -> Result<TurnPlacement, Error> {
        let tree = self.state.tree();
        let leaf = tree.active_leaf();
        let missing = || {
            session_err!(
                NotFound {
                    entity: SessionEntity::Turn
                },
                "the turn to replace does not exist"
            )
        };
        let replaced = |turn: TurnId| tree.turn(turn).ok_or_else(missing);
        // An original that failed before its claim ran no turn: the retry starts afresh.
        let retried = item
            .retry_of()
            .and_then(|retry_of| tree.turn_of_item(retry_of).map(|turn| (retry_of, turn)));
        let (parent, lineage) = match (retried, item.payload()) {
            (
                Some((retry_of_item, turn)),
                ItemPayload::Turn(
                    TurnPayload::Turn(_)
                    | TurnPayload::Regenerate { .. }
                    | TurnPayload::EditAndResend { .. }
                    | TurnPayload::CarryOutPlan(_),
                ),
            ) => {
                let lineage = TurnLineage::Retry {
                    supersedes: turn.turn_id,
                    retry_of_item,
                };
                (turn.parent_turn_id, lineage)
            }
            (None, ItemPayload::Turn(TurnPayload::Turn(_) | TurnPayload::CarryOutPlan(_))) => {
                (leaf, TurnLineage::New)
            }
            (None, ItemPayload::Turn(TurnPayload::Regenerate { turn })) => (
                replaced(*turn)?.parent_turn_id,
                TurnLineage::Regenerate { supersedes: *turn },
            ),
            (None, ItemPayload::Turn(TurnPayload::EditAndResend { turn, .. })) => (
                replaced(*turn)?.parent_turn_id,
                TurnLineage::Edit { supersedes: *turn },
            ),
            _ => {
                return Err(session_err!(
                    InvalidValue { field: "item_kind" },
                    "this item does not start a turn"
                ));
            }
        };
        let work = match (lineage, item.payload()) {
            (TurnLineage::New, ItemPayload::Turn(TurnPayload::CarryOutPlan(work))) => {
                Some(self.plan_turn(work, ids)?)
            }
            _ => None,
        };
        let (start, plan_id) = tree.inherited_start(parent, lineage, work)?;
        Ok(TurnPlacement {
            parent,
            lineage,
            branch_start: parent != leaf,
            start,
            plan_id,
        })
    }

    /// The work of an accepted plan, unless the conversation changed since the decision.
    fn plan_turn(&self, work: &CarryOutPlan, ids: &mut dyn IdSource) -> Result<PlanTurn, Error> {
        let tree = self.state.tree();
        if tree.active_leaf() != Some(work.leaf)
            || tree.accepted_start(work.plan, work.leaf) != Some(work.start)
        {
            return Err(super::proposal::conflict(PlanConflict::LeafMoved));
        }
        Ok(PlanTurn {
            plan: work.plan,
            new_root: match work.start {
                PlanStart::Continue => None,
                PlanStart::Fresh => Some(ids.context_root_id()?),
            },
        })
    }

    /// Returns where a turn item's message comes from, or `None` for another kind.
    pub fn message_source<'a>(&self, item: &'a WorkItem) -> Option<MessageSource<'a>> {
        match item.payload() {
            ItemPayload::Turn(
                TurnPayload::Turn(message) | TurnPayload::EditAndResend { message, .. },
            ) => Some(MessageSource::Payload(message)),
            ItemPayload::Turn(TurnPayload::Regenerate { turn }) => {
                Some(MessageSource::OriginalOf(*turn))
            }
            ItemPayload::Turn(TurnPayload::CarryOutPlan(work)) => {
                Some(MessageSource::PlanNote(work.note.as_ref()))
            }
            _ => None,
        }
    }

    /// Plans a claim: `TurnStarted`, `UserMessage`, `ActiveBranchSet` on a branch start,
    /// `ContextRootCreated` for a fresh start from a plan, and
    /// `TurnFinished{failed: no_profile}` without a model, with the item's change.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Queue`] when the item is not the head of a free lane, the
    /// [`placement`](Self::placement) errors, and the errors of the builder and `ids`.
    pub fn claim_turn(
        &self,
        claim: TurnClaim,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let TurnClaim {
            item,
            model,
            message,
            at,
        } = claim;
        let row = self.queue.item(item).ok_or_else(|| {
            session_err!(
                NotFound {
                    entity: SessionEntity::WorkItem
                },
                "no such live queue item"
            )
        })?;
        let placement = self.placement(row, ids)?;
        let submitter = row.submitted().by;
        let mode = row.overrides().mode.unwrap_or(self.state.policy().mode());
        let turn_id = ids.turn_id()?;
        let master = Attribution {
            by: Actor::Master,
            at,
        };
        let failed = model.is_none();
        let mut builder = self.begin(at);
        builder.settle_choice(item, model.as_ref(), ids)?;
        let (profile_id, provider_kind, model_name) = match model {
            Some(choice) => (Some(choice.profile_id), choice.provider_kind, choice.model),
            None => (None, BoundedText::default(), BoundedText::default()),
        };
        builder.event(
            ids.event_id()?,
            submitter,
            TurnStarted {
                turn_id,
                item_id: item,
                parent_turn_id: placement.parent,
                lineage: placement.lineage,
                profile_id,
                provider_kind,
                model: model_name,
                mode,
                start: placement.start,
                plan_id: placement.plan_id,
            },
        )?;
        let (content, attachments) = message.into_parts();
        builder.event(
            ids.event_id()?,
            submitter,
            UserMessage {
                turn_id,
                message_id: ids.message_id()?,
                content,
                attachments,
            },
        )?;
        if placement.branch_start {
            builder.event(
                ids.event_id()?,
                Actor::Master,
                ActiveBranchSet {
                    leaf_turn_id: turn_id,
                    item_id: None,
                    cause: BranchCause::BranchStarted,
                },
            )?;
        }
        if let Some(root) = self.plan_root(&placement, turn_id) {
            let event = ContextRootCreated { root, run: None };
            builder.event(ids.event_id()?, Actor::Master, event)?;
        }
        if failed {
            builder.event(
                ids.event_id()?,
                Actor::Master,
                TurnFinished {
                    turn_id,
                    end: TurnEnd::Failed {
                        effects: work_queue::Effects::None,
                        class: FailureClass::NoProfile,
                        message: None,
                        detail: None,
                    },
                    cleanup_incomplete: false,
                    rounds: 0,
                    usage: event_records::Usage::default(),
                    active_ms: 0,
                    wall_ms: 0,
                    changes: None,
                },
            )?;
            let outcome = FinishOutcome::Failed {
                class: FailureClass::NoProfile,
                message: None,
            };
            let mutations = self
                .queue
                .claim_and_finish(item, outcome, master)
                .map_err(queue_error)?;
            builder.queue_all(mutations);
        } else {
            builder.queue(self.queue.claim(item, master).map_err(queue_error)?);
        }
        builder.finish()
    }

    /// The root a turn's commit creates when it starts fresh from its plan.
    fn plan_root(&self, placement: &TurnPlacement, turn: TurnId) -> Option<ContextRoot> {
        let tree = self.state.tree();
        let id = placement
            .start
            .root
            .filter(|root| tree.root(*root).is_none())?;
        let parent = tree.turn(placement.parent?)?;
        Some(ContextRoot {
            head: RootHead {
                id,
                previous: parent.exit.root,
                place: RootPlace::BeforeRound {
                    turn,
                    round: NonZeroU32::MIN,
                },
                anchor: Anchor::Turn(parent.turn_id),
            },
            seed: RootSeed::Plan(placement.plan_id?),
            kept: BoundedVec::empty(),
        })
    }

    /// Plans the steer boundary: `SteerDelivered` per pending steer item, in lane order.
    ///
    /// `resolve` turns a queued message into its event form.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Validation`] with `TurnNotRunning` and `EmptyCommit` without pending
    /// steer, and the errors of `resolve`, the builder and `ids`.
    pub fn deliver_steer(
        &self,
        at: Timestamp,
        resolve: &dyn Fn(&TurnMessage) -> Result<ResolvedMessage, Error>,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let running = self
            .state
            .running()
            .ok_or_else(|| crate::failure::violated(ValidationRule::TurnNotRunning))?;
        let turn_id = running.turn_id();
        let before_round = running.rounds().saturating_add(1);
        let by = Attribution {
            by: Actor::Master,
            at,
        };
        let mut builder = self.begin(at);
        for item in self.queue.pending_steer() {
            let Some(MessageSource::Payload(message)) = self.message_source(item) else {
                continue;
            };
            let (content, attachments) = resolve(message)?.into_parts();
            builder.event(
                ids.event_id()?,
                item.submitted().by,
                SteerDelivered {
                    turn_id,
                    item_id: item.id(),
                    message_id: ids.message_id()?,
                    before_round,
                    content,
                    attachments,
                },
            )?;
        }
        builder.queue_all(self.queue.deliver_steer(turn_id, by).map_err(queue_error)?);
        builder.finish()
    }
}
