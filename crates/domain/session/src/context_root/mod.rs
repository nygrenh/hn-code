//! What a branch's model requests start reading from.
//!
//! A context root replaces everything before a point of the branch with one text. The turn
//! tree never changes; each turn names the root it began with and the one a follow-up uses.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{fmt, num::NonZeroU32};

use event_records::{BoundedVec, Content, EventSeq};
use id_base::{ContextRootId, MessageId, PlanId, SummaryId, TurnId};
use time_base::Timestamp;

/// Most user messages one root keeps word for word.
pub const MAX_KEPT_MESSAGES: usize = 128;

/// Whether automatic summaries are held off on a branch.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum AutoHold {
    /// Summaries start at the usual trigger.
    #[default]
    None,
    /// Summaries wait until the input limit is reached, because one was undone.
    UntilFull,
}

/// What a model request on a branch starts from. The default reads the whole branch.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct ContextStart {
    /// The root; `None` reads from the first turn.
    pub root: Option<ContextRootId>,
    /// The hold, which stays with the branch.
    pub hold: AutoHold,
}

/// The last thing a root covers.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Anchor {
    /// All of a turn.
    Turn(TurnId),
    /// A turn up to one of its rounds.
    Round {
        /// The turn.
        turn: TurnId,
        /// The last covered round.
        round: NonZeroU32,
    },
}

impl Anchor {
    /// Returns the last turn it covers something of.
    pub const fn turn(self) -> TurnId {
        match self {
            Self::Turn(turn) | Self::Round { turn, .. } => turn,
        }
    }

    /// Returns the last covered round; `None` covers the whole turn.
    pub const fn round(self) -> Option<NonZeroU32> {
        match self {
            Self::Turn(_) => None,
            Self::Round { round, .. } => Some(round),
        }
    }
}

/// Where a root was made. Later requests on this line use it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RootPlace {
    /// After an ended turn.
    AfterTurn(TurnId),
    /// Before the next round of a running turn.
    BeforeRound {
        /// The turn.
        turn: TurnId,
        /// The first round that uses the root.
        round: NonZeroU32,
    },
}

impl RootPlace {
    /// Returns the turn it was made in or after.
    pub const fn turn(self) -> TurnId {
        match self {
            Self::AfterTurn(turn) | Self::BeforeRound { turn, .. } => turn,
        }
    }

    /// Returns the first round that uses the root; `None` after the turn.
    pub const fn before_round(self) -> Option<NonZeroU32> {
        match self {
            Self::AfterTurn(_) => None,
            Self::BeforeRound { round, .. } => Some(round),
        }
    }

    /// Whether `turn`'s first request already used a root made here.
    pub(crate) fn opens(self, turn: TurnId) -> bool {
        self.turn() == turn && self.before_round() == Some(NonZeroU32::MIN)
    }
}

/// A root's pointers, without its text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RootHead {
    /// The root.
    pub id: ContextRootId,
    /// The root that was in effect at its place.
    pub previous: Option<ContextRootId>,
    /// Where it was made.
    pub place: RootPlace,
    /// The last thing it covers.
    pub anchor: Anchor,
}

/// The text a root starts from.
#[derive(Clone, Eq, PartialEq)]
pub enum RootSeed {
    /// A summary of what it covers.
    Summary {
        /// The run that wrote it.
        summary: SummaryId,
        /// The summary.
        text: Content,
        /// The accepted plan it carries word for word.
        carried_plan: Option<PlanId>,
    },
    /// An accepted plan.
    Plan(PlanId),
}

impl RootSeed {
    /// Returns the plan the model reads with the root.
    pub const fn plan(&self) -> Option<PlanId> {
        match self {
            Self::Summary { carried_plan, .. } => *carried_plan,
            Self::Plan(plan) => Some(*plan),
        }
    }
}

impl fmt::Debug for RootSeed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Summary {
                summary,
                carried_plan,
                ..
            } => formatter
                .debug_struct("Summary")
                .field("summary", summary)
                .field("carried_plan", carried_plan)
                .finish_non_exhaustive(),
            Self::Plan(plan) => formatter.debug_tuple("Plan").field(plan).finish(),
        }
    }
}

/// A covered user message that requests still carry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeptMessage {
    /// The message.
    pub message: MessageId,
    /// Bytes kept from its start; `None` keeps all of it.
    pub kept_bytes: Option<NonZeroU32>,
}

/// A text that replaces everything up to its anchor for later requests.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextRoot {
    /// Its pointers.
    pub head: RootHead,
    /// What it starts from.
    pub seed: RootSeed,
    /// Covered user messages that stay word for word, oldest first.
    pub kept: BoundedVec<KeptMessage, MAX_KEPT_MESSAGES>,
}

/// One `context_roots` row with its `context_root_messages`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextRootRecord {
    /// The root.
    pub root: ContextRoot,
    /// The event.
    pub created_seq: EventSeq,
    /// When.
    pub created_at: Timestamp,
}

/// How much of the conversation the writer of a summary was given.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SummaryMethod {
    /// The whole next request.
    Whole,
    /// The request up to the anchor.
    ToAnchor,
    /// A shortened transcript, in pieces.
    Transcript,
}

/// Where a message stands on its turn: what the rule for kept messages needs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MessagePlace {
    /// The message.
    pub message_id: MessageId,
    /// Its turn.
    pub turn_id: TurnId,
    /// The round it precedes; 0 for the turn's user message.
    pub before_round: u32,
    /// Its event.
    pub seq: EventSeq,
}
