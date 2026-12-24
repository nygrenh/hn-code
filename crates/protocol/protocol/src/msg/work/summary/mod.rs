//! `WorkItemSummary` and the typed `WorkItemDetail.payload`.
use crate::prelude::*;

use id_base::{ItemId, TurnId};
use serde::{Deserialize, Serialize};

use super::item::{
    CarryOutPlanItem, EditAndResendItem, ExecuteItem, RegenerateItem, SelectContextRootItem,
    SetActiveBranchItem, SetPolicyItem, SetTitleItem, StopItem, SummariseItem, TurnItem,
};
use crate::types::{
    Delivery, Ext, ItemKind, ItemStateW, LaneKind, MAX_NAME, OpenEnum, TurnOverrides, UnixMillis,
    WireActor, ext_list,
};
use crate::validate::{BoundReason, bound, opt_text, text};

const MAX_ITEM_PREVIEW: usize = 512;

/// A queue lane: kind plus optional key (for example `title`).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaneW {
    /// Lane kind.
    pub kind: LaneKind,
    /// Lane key, at most 64 bytes.
    pub key: Option<String>,
}

impl Validate for LaneW {
    fn validate(&self) -> Result<(), Error> {
        opt_text("lane.key", self.key.as_deref(), 1, MAX_NAME)
    }
}

/// A work item as shown in queues and feeds.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkItemSummary {
    /// The item.
    pub item_id: ItemId,
    /// Its lane.
    pub lane: LaneW,
    /// Item kind (code 4 is never emitted).
    pub kind: ItemKind,
    /// Position within the lane.
    pub position: u32,
    /// State and outcome.
    pub state: ItemStateW,
    /// Per-item revision for edit preconditions.
    pub revision: u32,
    /// Delivery of turn items.
    pub delivery: Option<Delivery>,
    /// Overrides of turn items.
    pub overrides: Option<TurnOverrides>,
    /// Preview, at most 512 bytes.
    pub preview: String,
    /// The turn this item ran as.
    pub turn_id: Option<TurnId>,
    /// The item this retries.
    pub retry_of: Option<ItemId>,
    /// The target of a stop item.
    pub target: Option<ItemId>,
    /// Submitter.
    pub submitted_by: WireActor,
    /// Submission time.
    pub submitted_at_ms: UnixMillis,
    /// Last editor.
    pub last_edited_by: Option<WireActor>,
    /// Last change time.
    pub updated_at_ms: UnixMillis,
    /// Extensions.
    pub ext: Vec<Ext>,
}

impl Validate for WorkItemSummary {
    fn validate(&self) -> Result<(), Error> {
        self.lane.validate()?;
        self.state.validate()?;
        text("preview", &self.preview, 0, MAX_ITEM_PREVIEW)?;
        ext_list(&self.ext)
    }
}

/// Typed `WorkItemDetail.payload`; the `OpenEnum` tag is the item kind.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkItemPayload {
    /// `turn`.
    Turn(TurnItem),
    /// `regenerate`.
    Regenerate(RegenerateItem),
    /// `edit_and_resend`.
    EditAndResend(EditAndResendItem),
    /// `set_policy`.
    SetPolicy(SetPolicyItem),
    /// `set_active_branch`.
    SetActiveBranch(SetActiveBranchItem),
    /// `execute`.
    Execute(ExecuteItem),
    /// `generate_title` (no payload).
    GenerateTitle,
    /// `stop`.
    Stop(StopItem),
    /// `set_title`.
    SetTitle(SetTitleItem),
    /// `carry_out_plan`.
    CarryOutPlan(CarryOutPlanItem),
    /// `summarise`.
    Summarise(SummariseItem),
    /// `select_context_root`.
    SelectContextRoot(SelectContextRootItem),
}

impl Validate for WorkItemPayload {
    fn validate(&self) -> Result<(), Error> {
        match self {
            Self::Turn(item) => item.validate(),
            Self::Regenerate(item) => item.validate(),
            Self::EditAndResend(item) => item.validate(),
            Self::SetPolicy(item) => item.validate(),
            Self::SetActiveBranch(item) => item.validate(),
            Self::Execute(item) => item.validate(),
            Self::GenerateTitle => Ok(()),
            Self::Stop(item) => item.validate(),
            Self::SetTitle(item) => item.validate(),
            Self::CarryOutPlan(item) => item.validate(),
            Self::Summarise(item) => item.validate(),
            Self::SelectContextRoot(item) => item.validate(),
        }
    }
}

impl WorkItemPayload {
    /// The item kind this payload belongs to.
    pub const fn kind(&self) -> ItemKind {
        match self {
            Self::Turn(_) => ItemKind::TURN,
            Self::Regenerate(_) => ItemKind::REGENERATE,
            Self::EditAndResend(_) => ItemKind::EDIT_AND_RESEND,
            Self::SetPolicy(_) => ItemKind::SET_POLICY,
            Self::SetActiveBranch(_) => ItemKind::SET_ACTIVE_BRANCH,
            Self::Execute(_) => ItemKind::EXECUTE,
            Self::GenerateTitle => ItemKind::GENERATE_TITLE,
            Self::Stop(_) => ItemKind::STOP,
            Self::SetTitle(_) => ItemKind::SET_TITLE,
            Self::CarryOutPlan(_) => ItemKind::CARRY_OUT_PLAN,
            Self::Summarise(_) => ItemKind::SUMMARISE,
            Self::SelectContextRoot(_) => ItemKind::SELECT_CONTEXT_ROOT,
        }
    }

    /// Encodes as an `OpenEnum` tagged with the item kind.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Encode`] when postcard fails.
    pub fn to_open(&self) -> Result<OpenEnum, Error> {
        let tag = self.kind().get();
        match self {
            Self::Turn(item) => OpenEnum::pack(tag, item),
            Self::Regenerate(item) => OpenEnum::pack(tag, item),
            Self::EditAndResend(item) => OpenEnum::pack(tag, item),
            Self::SetPolicy(item) => OpenEnum::pack(tag, item),
            Self::SetActiveBranch(item) => OpenEnum::pack(tag, item),
            Self::Execute(item) => OpenEnum::pack(tag, item),
            Self::GenerateTitle => OpenEnum::pack(tag, &()),
            Self::Stop(item) => OpenEnum::pack(tag, item),
            Self::SetTitle(item) => OpenEnum::pack(tag, item),
            Self::CarryOutPlan(item) => OpenEnum::pack(tag, item),
            Self::Summarise(item) => OpenEnum::pack(tag, item),
            Self::SelectContextRoot(item) => OpenEnum::pack(tag, item),
        }
    }

    /// Decodes an `OpenEnum`; `Ok(None)` for an unknown kind.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidBody`] when a known kind has a malformed body.
    pub fn from_open(open: &OpenEnum) -> Result<Option<Self>, Error> {
        Ok(Some(match ItemKind::new(open.tag) {
            ItemKind::TURN => Self::Turn(open.unpack()?),
            ItemKind::REGENERATE => Self::Regenerate(open.unpack()?),
            ItemKind::EDIT_AND_RESEND => Self::EditAndResend(open.unpack()?),
            ItemKind::SET_POLICY => Self::SetPolicy(open.unpack()?),
            ItemKind::SET_ACTIVE_BRANCH => Self::SetActiveBranch(open.unpack()?),
            ItemKind::EXECUTE => Self::Execute(open.unpack()?),
            ItemKind::GENERATE_TITLE => {
                open.unpack::<()>()?;
                Self::GenerateTitle
            }
            ItemKind::STOP => Self::Stop(open.unpack()?),
            ItemKind::SET_TITLE => Self::SetTitle(open.unpack()?),
            ItemKind::CARRY_OUT_PLAN => Self::CarryOutPlan(open.unpack()?),
            ItemKind::SUMMARISE => Self::Summarise(open.unpack()?),
            ItemKind::SELECT_CONTEXT_ROOT => Self::SelectContextRoot(open.unpack()?),
            _ => return Ok(None),
        }))
    }
}
