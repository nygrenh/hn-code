//! The payload of the turn that carries out an accepted plan.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use id_base::{PlanId, TurnId};

text_enum!(
    /// What the model reads when it carries out a plan.
    PlanStart, "start" {
        /// The whole branch so far.
        Continue = "continue",
        /// Only the plan.
        Fresh = "fresh",
    }
);

bounded_text!(
    /// What the user added when accepting a plan: 1 to 24 576 bytes.
    PlanNote,
    "note",
    1,
    24_576
);

/// The work a user started by accepting a plan.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CarryOutPlan {
    /// The accepted plan.
    pub plan: PlanId,
    /// The active leaf the user decided on; the work must continue from it.
    pub leaf: TurnId,
    /// What the model reads.
    pub start: PlanStart,
    /// What the user added.
    pub note: Option<PlanNote>,
}

impl CarryOutPlan {
    pub(super) fn text_bytes(&self) -> usize {
        self.note.as_ref().map_or(0, |note| note.as_str().len())
    }
}
