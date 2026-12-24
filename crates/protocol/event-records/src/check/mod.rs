//! Field validation run on every body decode (`Read`) and encode (`Write`).
use crate::prelude::*;

use id_base::{
    ApprovalId, AttemptId, BlockId, ContextRootId, ItemId, MasterId, MessageId, PlanId, ProfileId,
    ProjectId, RuleId, SummaryChoiceId, SummaryId, ToolCallId, TurnId,
};
use integrity_base::{BlobDigest, EnvironmentIdentity};
use time_base::Timestamp;

/// Which side of the format a check runs on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CheckMode {
    /// Decoding stored or received bytes: unknown codes and ext tags are kept.
    Read,
    /// Encoding a new record: only registered values may be written (E8, E10).
    Write,
}

/// Validates bounds and invariants that the type alone does not guarantee.
pub(crate) trait Check {
    fn check(&self, mode: CheckMode) -> Result<(), Error>;
}

/// Implements [`Check`] as a no-op for types valid by construction.
macro_rules! always_valid {
    ($($type:ty),+ $(,)?) => {
        $(
            impl Check for $type {
                fn check(&self, _mode: CheckMode) -> Result<(), Error> {
                    Ok(())
                }
            }
        )+
    };
}

always_valid!(
    bool,
    u16,
    u32,
    u64,
    i32,
    ApprovalId,
    AttemptId,
    BlockId,
    BlobDigest,
    ContextRootId,
    EnvironmentIdentity,
    ItemId,
    MasterId,
    MessageId,
    PlanId,
    ProfileId,
    ProjectId,
    RuleId,
    SummaryChoiceId,
    SummaryId,
    Timestamp,
    ToolCallId,
    TurnId,
);

impl<T> Check for Option<T>
where
    T: Check,
{
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        self.as_ref().map_or(Ok(()), |value| value.check(mode))
    }
}
