//! Id and secret minting over the operating system's entropy.
use crate::prelude::*;

use session::{
    ActorInstance, IdSource,
    re_exports::{
        ApprovalId, ContextRootId, EventId, ItemId, MessageId, PlanId, RuleId, SummaryChoiceId,
        SummaryId, TurnId,
    },
};

/// Mints the ids of a genesis commit.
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

/// Fills `N` random bytes.
pub(crate) fn random_bytes<const N: usize>() -> Result<[u8; N], Error> {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes).map_err(|source| {
        master_runtime_err!(Entropy, "no entropy for a secret", source.to_string())
    })?;
    Ok(bytes)
}

/// Mints an actor instance for a lease taken outside an actor.
pub(crate) fn instance() -> Result<ActorInstance, Error> {
    let id = ItemId::random().map_err(|source| Error::entropy(source, "no entropy for an id"))?;
    Ok(ActorInstance::from_bytes(id.into_bytes()))
}

/// Mints an id through `random`, mapping an entropy failure.
pub(crate) fn mint<T, E: Into<base::BoxError>>(
    random: impl FnOnce() -> Result<T, E>,
) -> Result<T, Error> {
    random().map_err(|source| Error::entropy(source, "no entropy for an id"))
}
