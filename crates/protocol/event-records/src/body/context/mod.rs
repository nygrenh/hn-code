//! Context kinds (0x0500-0x05FF): what a branch's requests start reading from.
use crate::prelude::*;

use id_base::{ContextRootId, ItemId, PlanId, TurnId};

use crate::{AutoHold, BoundedVec, ContextSeed, KeptMessage};

event_body!(
    /// `0x0502`, critical: a text replaced everything up to an anchor for later requests.
    ContextRootCreated {
        root_id: ContextRootId,
        previous_root_id: Option<ContextRootId>,
        /// Where it was made: before a round of this turn, or after the turn.
        at_turn_id: TurnId,
        before_round: Option<u32>,
        /// The last thing it covers: a round of this turn, or all of it.
        anchor_turn_id: TurnId,
        anchor_round: Option<u32>,
        seed: ContextSeed,
        /// The plan it starts from, or the accepted plan a summary carries.
        plan_id: Option<PlanId>,
        /// Covered user messages that stay word for word, oldest first.
        kept_messages: BoundedVec<KeptMessage, 128>,
    }
);

event_body!(
    /// `0x0503`, critical: a user chose what follow-ups of a turn start from.
    ContextRootSelected {
        turn_id: TurnId,
        /// `None` reads the whole branch.
        root_id: Option<ContextRootId>,
        hold: AutoHold,
        item_id: ItemId,
    }
);
