//! Answers to plans from wire DTOs.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use protocol::{PlanAnswerW, WireError};
use session::{PlanAnswer, PlanChoice};
use session_runtime::RespondPlanRequest;
use work_queue::{PlanNote, PlanStart};

use super::check;
use crate::wire::errors::malformed_request;

/// An answer to a plan; the acting party comes from the connection.
pub(crate) fn respond_plan(
    body: &protocol::RespondPlan,
    by: work_queue::Actor,
) -> Result<RespondPlanRequest, WireError> {
    let choice = match &body.answer {
        PlanAnswerW::Accept { start, note } => PlanChoice::Accept {
            start: match *start {
                protocol::PlanStart::CONTINUE => PlanStart::Continue,
                protocol::PlanStart::FRESH => PlanStart::Fresh,
                _ => return Err(malformed_request("start")),
            },
            note: note
                .as_deref()
                .map(|note| check("note", PlanNote::new(note)))
                .transpose()?,
        },
        PlanAnswerW::Reject => PlanChoice::Reject,
    };
    Ok(RespondPlanRequest {
        answer: PlanAnswer {
            plan: body.plan_id,
            expected_leaf: body.expected_leaf,
            choice,
        },
        by,
        key: body.idempotency_key,
    })
}
