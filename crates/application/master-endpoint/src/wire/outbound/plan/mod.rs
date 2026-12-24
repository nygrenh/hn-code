//! Plan answers to wire DTOs.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use protocol::{PlanDecisionW, PreconditionCurrent};
use session::PlanDecision;
use session_runtime::{PlanOutcome, PlanRefusal, PlanResponded};
use work_queue::PlanStart;

use super::{queue_actor, replayed};

pub(crate) const fn plan_start(start: PlanStart) -> protocol::PlanStart {
    match start {
        PlanStart::Continue => protocol::PlanStart::CONTINUE,
        PlanStart::Fresh => protocol::PlanStart::FRESH,
    }
}

pub(crate) const fn plan_responded(responded: &PlanResponded) -> protocol::PlanResponded {
    protocol::PlanResponded {
        plan_id: responded.plan,
        decision: match responded.decision {
            PlanDecision::Accepted { start, item } => PlanDecisionW::Accepted {
                start: plan_start(start),
                item_id: item,
            },
            PlanDecision::Rejected => PlanDecisionW::Rejected,
        },
        replayed: replayed(responded.replayed),
    }
}

/// Why a plan cannot be answered now, as the state the client has to show.
pub(crate) fn plan_refusal(reason: PlanRefusal) -> PreconditionCurrent {
    match reason {
        PlanRefusal::Decided { outcome, by } => PreconditionCurrent::PlanDecided {
            outcome: match outcome {
                PlanOutcome::Accepted => protocol::PlanOutcome::ACCEPTED,
                PlanOutcome::Rejected => protocol::PlanOutcome::REJECTED,
            },
            by: by.map(queue_actor),
        },
        PlanRefusal::Superseded => PreconditionCurrent::PlanSuperseded,
        PlanRefusal::LeafMoved => PreconditionCurrent::LeafMoved,
        PlanRefusal::TurnRunning => PreconditionCurrent::TurnRunning,
        PlanRefusal::LaneNotEmpty => PreconditionCurrent::LaneNotEmpty,
    }
}
