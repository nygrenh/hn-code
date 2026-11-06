//! Session kinds (0x0001-0x00FF).
use crate::prelude::*;

use id_base::{ApprovalId, ItemId, MasterId, ProfileId, ProjectId, RuleId, TurnId};

use crate::{AllowRule, BoundedText, BoundedVec, BranchCause, Mode, TitleSource};

event_body!(
    /// `0x0001`, critical: the genesis record binding session and master.
    SessionCreated {
        master_id: MasterId,
        project_id: ProjectId,
        mode: Mode,
        default_profile_id: Option<ProfileId>,
    }
);

event_body!(
    /// `0x0002`: the session title changed.
    TitleSet {
        title: BoundedText<200>,
        source: TitleSource,
        item_id: Option<ItemId>,
    }
);

event_body!(
    /// `0x0003`, critical: the resulting session policy (not a delta).
    PolicySet {
        item_id: Option<ItemId>,
        mode: Mode,
        default_profile_id: Option<ProfileId>,
        approval_timeout_ms: Option<u64>,
        rules_added: BoundedVec<AllowRule, 32>,
        rules_removed: BoundedVec<RuleId, 32>,
    }
);

event_body!(
    /// `0x0004`: an allow-rule remembered from an approval.
    AllowRuleAdded {
        rule: AllowRule,
        approval_id: Option<ApprovalId>,
    }
);

event_body!(
    /// `0x0005`, critical: the shared active branch leaf changed.
    ActiveBranchSet {
        leaf_turn_id: TurnId,
        item_id: Option<ItemId>,
        cause: BranchCause,
    }
);
