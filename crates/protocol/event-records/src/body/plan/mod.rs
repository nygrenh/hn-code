//! Plan kinds (0x0600-0x06FF): what the model proposed and what a user decided.
use crate::prelude::*;

use id_base::{ItemId, PlanId, ToolCallId, TurnId};

use crate::{BoundedText, PlanDecision, PlanStart};

event_body!(
    /// `0x0600`: a script handed in a plan. A plan never changes afterwards.
    PlanProposed {
        plan_id: PlanId,
        turn_id: TurnId,
        /// The script that called `propose_plan`.
        tool_call_id: ToolCallId,
        /// The newest plan on the branch that this one replaces.
        revises_plan_id: Option<PlanId>,
        title: BoundedText<200>,
        /// The whole plan as Markdown.
        body: BoundedText<24_576>,
    }
);

event_body!(
    /// `0x0601`: a user accepted or rejected a plan. The header names who decided.
    PlanDecided {
        plan_id: PlanId,
        /// The active leaf the decision was made on.
        leaf_turn_id: TurnId,
        decision: PlanDecision,
        /// Set exactly when the plan was accepted.
        start: Option<PlanStart>,
        /// The queued work item that carries the plan out; set exactly when accepted.
        start_item_id: Option<ItemId>,
    }
);
