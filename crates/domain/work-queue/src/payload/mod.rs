//! Per-kind item payloads; the lane decides which payload family it holds.
use crate::prelude::*;

use id_base::{ItemId, TurnId};

pub use content::{
    Attachment, AttachmentName, ContentPreview, InlineText, MessageContent, TurnMessage,
    UploadMediaType,
};
pub use context::{SelectContextRoot, SummaryFocus};
pub use plan::{CarryOutPlan, PlanNote, PlanStart};
pub use policy::{
    AllowMatcher, AllowRuleSpec, AllowRuleTool, ApprovalTimeout, Effect, PolicyRuleChange,
    ProfileChoice, RulePattern, SetPolicy, TimeoutChoice,
};
pub use workspace::{Argv, ExecuteCommand, ExecuteTimeout, WorkingDir};

mod content;
mod context;
mod plan;
mod policy;
mod workspace;

text_enum!(
    /// The stored item kinds. Retry is a command, not a kind.
    ItemKind, "item_kind" {
        /// A user turn.
        Turn = "turn",
        /// Regenerates a turn.
        Regenerate = "regenerate",
        /// Edits a turn's message and resends it.
        EditAndResend = "edit_and_resend",
        /// Changes the session policy.
        SetPolicy = "set_policy",
        /// Switches the active branch.
        SetActiveBranch = "set_active_branch",
        /// Carries out a plan the user accepted.
        CarryOutPlan = "carry_out_plan",
        /// Summarises the conversation so far for later requests.
        Summarise = "summarise",
        /// Undoes or redoes a summary.
        SelectContextRoot = "select_context_root",
        /// Runs a command in the project folder.
        Execute = "execute",
        /// Generates the session title.
        GenerateTitle = "generate_title",
        /// The durable record of a Stop.
        Stop = "stop",
        /// The durable record of a rename.
        SetTitle = "set_title",
    }
);

/// What a queued payload may be replaced with.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ItemFamily {
    /// Turn, regenerate and edit-and-resend are interchangeable.
    Message,
    /// Every other kind only replaces itself.
    Single(ItemKind),
}

impl ItemKind {
    /// Returns the lane kind that holds this item kind.
    pub const fn lane_kind(self) -> LaneKind {
        match self {
            Self::Turn
            | Self::Regenerate
            | Self::EditAndResend
            | Self::SetPolicy
            | Self::SetActiveBranch
            | Self::CarryOutPlan
            | Self::Summarise
            | Self::SelectContextRoot => LaneKind::Turn,
            Self::Execute => LaneKind::Workspace,
            Self::GenerateTitle => LaneKind::Background,
            Self::Stop | Self::SetTitle => LaneKind::Control,
        }
    }

    /// Returns the replace family.
    pub const fn family(self) -> ItemFamily {
        match self {
            Self::Turn | Self::Regenerate | Self::EditAndResend => ItemFamily::Message,
            other => ItemFamily::Single(other),
        }
    }

    /// Returns `true` when the kind accepts per-turn overrides.
    pub const fn allows_overrides(self) -> bool {
        matches!(
            self,
            Self::Turn | Self::Regenerate | Self::EditAndResend | Self::CarryOutPlan
        )
    }

    /// Returns `true` when the kind can be a steer item.
    pub const fn allows_steer(self) -> bool {
        matches!(self, Self::Turn)
    }
}

bounded_text!(
    /// A session title, at most 200 bytes.
    Title,
    "title",
    0,
    200
);

/// What a Stop targets.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum StopScope {
    /// The running turn-lane item, if any.
    RunningTurn,
    /// One item in any lane.
    Item(ItemId),
    /// Every running item, and every queued item is cancelled.
    Everything,
}

/// A turn-lane payload.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TurnPayload {
    /// A user turn.
    Turn(TurnMessage),
    /// Regenerates `turn` with the same user content.
    Regenerate {
        /// The turn to supersede.
        turn: TurnId,
    },
    /// Resends `turn` with a new message.
    EditAndResend {
        /// The turn to supersede.
        turn: TurnId,
        /// The new message.
        message: TurnMessage,
    },
    /// Changes the session policy, ordered with the turns around it.
    SetPolicy(SetPolicy),
    /// Switches the active branch, ordered with the turns around it.
    SetActiveBranch {
        /// The new active leaf.
        leaf: TurnId,
    },
    /// Carries out an accepted plan. Only the answer to a plan makes this item.
    CarryOutPlan(CarryOutPlan),
    /// Summarises the branch up to the active leaf, ordered with the turns around it.
    Summarise {
        /// What the summary should pay attention to.
        focus: Option<SummaryFocus>,
    },
    /// Undoes or redoes a summary, ordered with the turns around it.
    SelectContextRoot(SelectContextRoot),
}

/// A background-lane payload.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BackgroundPayload {
    /// Generates the session title.
    GenerateTitle {
        /// The turn to title from.
        from_turn: TurnId,
    },
}

/// A control-lane payload: an audit record born terminal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ControlPayload {
    /// A Stop.
    Stop(StopScope),
    /// A rename.
    SetTitle(Title),
}

/// The payload of any item.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ItemPayload {
    /// Turn lane.
    Turn(TurnPayload),
    /// Workspace lane.
    Workspace(ExecuteCommand),
    /// Background lane.
    Background(BackgroundPayload),
    /// Control lane.
    Control(ControlPayload),
}

impl ItemPayload {
    /// Returns the item kind.
    pub fn kind(&self) -> ItemKind {
        match self {
            Self::Turn(TurnPayload::Turn(_)) => ItemKind::Turn,
            Self::Turn(TurnPayload::Regenerate { .. }) => ItemKind::Regenerate,
            Self::Turn(TurnPayload::EditAndResend { .. }) => ItemKind::EditAndResend,
            Self::Turn(TurnPayload::SetPolicy(_)) => ItemKind::SetPolicy,
            Self::Turn(TurnPayload::SetActiveBranch { .. }) => ItemKind::SetActiveBranch,
            Self::Turn(TurnPayload::CarryOutPlan(_)) => ItemKind::CarryOutPlan,
            Self::Turn(TurnPayload::Summarise { .. }) => ItemKind::Summarise,
            Self::Turn(TurnPayload::SelectContextRoot(_)) => ItemKind::SelectContextRoot,
            Self::Workspace(_) => ItemKind::Execute,
            Self::Background(BackgroundPayload::GenerateTitle { .. }) => ItemKind::GenerateTitle,
            Self::Control(ControlPayload::Stop(_)) => ItemKind::Stop,
            Self::Control(ControlPayload::SetTitle(_)) => ItemKind::SetTitle,
        }
    }

    /// Returns the text bytes the payload keeps in the session database.
    ///
    /// Blob content counts only its preview, because the queue byte bound
    /// limits inline storage rather than blob size.
    pub fn payload_bytes(&self) -> u64 {
        let bytes = match self {
            Self::Turn(TurnPayload::Turn(message))
            | Self::Turn(TurnPayload::EditAndResend { message, .. }) => message.text_bytes(),
            Self::Turn(TurnPayload::SetPolicy(policy)) => policy.text_bytes(),
            Self::Turn(TurnPayload::CarryOutPlan(work)) => work.text_bytes(),
            Self::Turn(TurnPayload::Summarise { focus }) => {
                focus.as_ref().map_or(0, |focus| focus.as_str().len())
            }
            Self::Workspace(command) => command.text_bytes(),
            Self::Control(ControlPayload::SetTitle(title)) => title.as_str().len(),
            Self::Turn(
                TurnPayload::Regenerate { .. }
                | TurnPayload::SetActiveBranch { .. }
                | TurnPayload::SelectContextRoot(_),
            )
            | Self::Background(_)
            | Self::Control(ControlPayload::Stop(_)) => 0,
        };
        u64::try_from(bytes).unwrap_or(u64::MAX)
    }
}
