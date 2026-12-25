//! Id minting over the operating system's entropy.
use crate::prelude::*;

use session::{
    IdSource,
    re_exports::{
        ApprovalId, ContextRootId, EventId, ItemId, MessageId, PlanId, RuleId, SummaryChoiceId,
        SummaryId, TurnId,
    },
};

/// Mints random ids; an entropy failure is `session::ErrorKind::Entropy`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct OsIds;

macro_rules! mint {
    ($name:ident, $type:ty) => {
        fn $name(&mut self) -> Result<$type, session::Error> {
            <$type>::random().map_err(|source| {
                error_base::translate(source, session::ErrorKind::Entropy, "no entropy for an id")
            })
        }
    };
}

impl IdSource for OsIds {
    mint!(event_id, EventId);
    mint!(turn_id, TurnId);
    mint!(message_id, MessageId);
    mint!(rule_id, RuleId);
    mint!(approval_id, ApprovalId);
    mint!(plan_id, PlanId);
    mint!(context_root_id, ContextRootId);
    mint!(summary_id, SummaryId);
    mint!(summary_choice_id, SummaryChoiceId);
}

/// Mints a work item id.
pub(crate) fn item_id() -> Result<ItemId, Error> {
    ItemId::random().map_err(|source| session_runtime_err!(Entropy, "no entropy for an id", source))
}

/// Mints an actor instance.
pub(crate) fn instance() -> Result<session::ActorInstance, Error> {
    let id = ItemId::random()
        .map_err(|source| session_runtime_err!(Entropy, "no entropy for an id", source))?;
    Ok(session::ActorInstance::from_bytes(id.into_bytes()))
}
