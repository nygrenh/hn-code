//! Plan replies to view types.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use protocol::{PlanDecisionW, PlanResponded};

use crate::view::{PlanDecision, PlanRespondedView, PlanStart};

pub(crate) const fn plan_responded(body: &PlanResponded) -> PlanRespondedView {
    PlanRespondedView {
        plan: body.plan_id,
        decision: match body.decision {
            PlanDecisionW::Accepted { start, item_id } => PlanDecision::Accepted {
                start: PlanStart::from_code(start.get()),
                item: item_id,
            },
            PlanDecisionW::Rejected => PlanDecision::Rejected,
        },
    }
}
