//! Id minting behind a port: this crate reads no entropy itself.
use crate::prelude::*;

use id_base::{
    ApprovalId, ContextRootId, EventId, MessageId, PlanId, RuleId, SummaryChoiceId, SummaryId,
    TurnId,
};

/// Mints the ids of planned events and rows.
///
/// An open, object-safe port. The runtime implements it over the operating
/// system's entropy; tests use counters.
///
/// # Errors
///
/// Every method returns [`ErrorKind::Entropy`] when no id can be minted. Nothing
/// has been planned in that case.
pub trait IdSource {
    /// Mints an event id.
    fn event_id(&mut self) -> Result<EventId, Error>;
    /// Mints a turn id.
    fn turn_id(&mut self) -> Result<TurnId, Error>;
    /// Mints a message id.
    fn message_id(&mut self) -> Result<MessageId, Error>;
    /// Mints an allow-rule id, when a policy or remember is applied.
    fn rule_id(&mut self) -> Result<RuleId, Error>;
    /// Mints an approval id.
    fn approval_id(&mut self) -> Result<ApprovalId, Error>;
    /// Mints a plan id.
    fn plan_id(&mut self) -> Result<PlanId, Error>;
    /// Mints a context root id.
    fn context_root_id(&mut self) -> Result<ContextRootId, Error>;
    /// Mints the id of a run that writes a summary.
    fn summary_id(&mut self) -> Result<SummaryId, Error>;
    /// Mints the id of a question which model writes a summary.
    fn summary_choice_id(&mut self) -> Result<SummaryChoiceId, Error>;
}
