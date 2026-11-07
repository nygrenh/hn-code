//! Control and recovery kinds.
use crate::prelude::*;

use event_records::{BoundedVec, RecoveryReason, StopResult, StopScope, StopTarget};
use id_base::ItemId;

mirror_event!(
    /// A stop was requested; terminal targets list `prior == result`.
    StopRequested {
        /// The control row.
        stop_item_id: ItemId,
        /// The scope.
        scope: StopScope,
        /// The named target.
        target_item_id: Option<ItemId>,
        /// The targets, executing ones first.
        targets: BoundedVec<StopTarget, 256>,
    }
);
debug_fields!(StopRequested: stop_item_id, scope, target_item_id, targets);

mirror_event!(
    /// A stop was applied to one item.
    StopApplied {
        /// The control row.
        stop_item_id: ItemId,
        /// The target.
        item_id: ItemId,
        /// The result.
        result: StopResult,
        /// Whether draining was cut short.
        cleanup_incomplete: bool,
    }
);
debug_fields!(StopApplied: stop_item_id, item_id, result, cleanup_incomplete);

mirror_event!(
    /// The first event of a recovery transaction.
    Recovered {
        /// Why.
        reason: RecoveryReason,
        /// The fence before this activation.
        prior_fence: u64,
        /// The interrupted items.
        items: BoundedVec<ItemId, 64>,
    }
);
debug_fields!(Recovered: reason, prior_fence, items);
