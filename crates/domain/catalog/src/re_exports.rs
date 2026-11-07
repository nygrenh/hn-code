//! Identifier and time types that appear in the catalog API. They stay owned by
//! `tau-id-base` and `tau-time-base`; raw UUIDs are not re-exported.

pub use id_base::{
    ApprovalId, DeviceId, IdempotencyKey, InviteId, MasterId, ProfileId, ProjectId, SessionId,
    TurnId,
};
pub use time_base::Timestamp;
