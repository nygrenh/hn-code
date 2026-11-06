//! Control and recovery kinds (0x0400-0x04FF).
use crate::prelude::*;

use id_base::ItemId;

use crate::{BoundedVec, RecoveryReason, StopResult, StopScope, StopTarget};

event_body!(
    /// `0x0400`: a stop was requested; terminal targets list `prior == result`.
    StopRequested {
        stop_item_id: ItemId,
        scope: StopScope,
        target_item_id: Option<ItemId>,
        targets: BoundedVec<StopTarget, 256>,
    }
);

event_body!(
    /// `0x0401`: a stop was applied to one item.
    StopApplied {
        stop_item_id: ItemId,
        item_id: ItemId,
        result: StopResult,
        cleanup_incomplete: bool,
    }
);

event_body!(
    /// `0x0402`: the first event of a recovery transaction.
    Recovered {
        reason: RecoveryReason,
        prior_fence: u64,
        items: BoundedVec<ItemId, 64>,
    }
);
