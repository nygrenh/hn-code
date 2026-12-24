//! Conversions between SQL columns and domain values (S3-3 §0).
use crate::prelude::*;

use catalog::{
    ApprovalOutcome, DataCollection, DeviceKind, FallbackPolicy, KeyStoreBackend, ParameterPolicy,
    Permission, QueueOrder, RetentionPolicy, SessionErrorReason, SessionMode, TitleSource,
};
use id_base::DeviceId;

use crate::error::corrupt;

const RESOLVED_BY_DEVICE: u8 = 1;
const RESOLVED_BY_MASTER: u8 = 0;

/// Generates the one text mapping of a SQL enum column.
macro_rules! text_enum {
    ($to:ident, $from:ident, $ty:ty, $entity:expr, $detail:literal, { $($variant:path => $text:literal),+ $(,)? }) => {
        pub(crate) const fn $to(value: $ty) -> &'static str {
            match value {
                $($variant => $text),+
            }
        }

        #[track_caller]
        pub(crate) fn $from(text: &str) -> StoreResult<$ty> {
            match text {
                $($text => Ok($variant),)+
                _ => Err(corrupt($entity, $detail)),
            }
        }
    };
}

text_enum!(backend_text, backend_from, KeyStoreBackend, CatalogEntity::Master, "key_store_backend", {
    KeyStoreBackend::File => "file",
    KeyStoreBackend::Os => "os",
});
text_enum!(device_kind_text, device_kind_from, DeviceKind, CatalogEntity::Device, "kind", {
    DeviceKind::Cli => "cli",
    DeviceKind::Gui => "gui",
    DeviceKind::Mobile => "mobile",
    DeviceKind::Other => "other",
});
text_enum!(data_collection_text, data_collection_from, DataCollection, CatalogEntity::Profile, "data_collection", {
    DataCollection::Default => "default",
    DataCollection::Allow => "allow",
    DataCollection::Deny => "deny",
});
text_enum!(error_reason_text, error_reason_from, SessionErrorReason, CatalogEntity::Session, "error_reason", {
    SessionErrorReason::Failed => "failed",
    SessionErrorReason::Interrupted => "interrupted",
});
text_enum!(fallback_policy_text, fallback_policy_from, FallbackPolicy, CatalogEntity::Profile, "allow_fallbacks", {
    FallbackPolicy::Default => "default",
    FallbackPolicy::Allow => "allow",
    FallbackPolicy::Deny => "deny",
});
text_enum!(mode_text, mode_from, SessionMode, CatalogEntity::Session, "mode", {
    SessionMode::Ask => "ask",
    SessionMode::Plan => "plan",
    SessionMode::Agent => "agent",
});
text_enum!(permission_text, permission_from, Permission, CatalogEntity::Master, "permission", {
    Permission::Ask => "ask",
    Permission::Allow => "allow",
});
text_enum!(outcome_text, outcome_from, ApprovalOutcome, CatalogEntity::Session, "last_resolved_outcome", {
    ApprovalOutcome::Approved => "approved",
    ApprovalOutcome::Denied => "denied",
    ApprovalOutcome::TimedOut => "timed_out",
    ApprovalOutcome::CancelledByStop => "cancelled_by_stop",
    ApprovalOutcome::Interrupted => "interrupted",
});
text_enum!(parameter_policy_text, parameter_policy_from, ParameterPolicy, CatalogEntity::Profile, "require_parameters", {
    ParameterPolicy::Default => "default",
    ParameterPolicy::Require => "require",
});
text_enum!(queue_order_text, queue_order_from, QueueOrder, CatalogEntity::ModelServer, "queue_order", {
    QueueOrder::ToEnd => "to_end",
    QueueOrder::TakeTurns => "take_turns",
});
text_enum!(retention_policy_text, retention_policy_from, RetentionPolicy, CatalogEntity::Profile, "zdr", {
    RetentionPolicy::Default => "default",
    RetentionPolicy::ZeroRetentionOnly => "zero_retention_only",
});
text_enum!(title_source_text, title_source_from, TitleSource, CatalogEntity::Session, "title_source", {
    TitleSource::None => "none",
    TitleSource::Auto => "auto",
    TitleSource::User => "user",
});

/// The `ACTOR(p)` columns of an optional attribution.
pub(crate) struct ActorColumns {
    /// `p_device`.
    pub(crate) device: Option<Vec<u8>>,
    /// `p_kind`.
    pub(crate) kind: Option<&'static str>,
}

impl From<Option<Actor>> for ActorColumns {
    fn from(actor: Option<Actor>) -> Self {
        match actor {
            None => Self {
                device: None,
                kind: None,
            },
            Some(Actor::Master) => Self {
                device: None,
                kind: Some("master"),
            },
            Some(Actor::Device(device)) => Self {
                device: Some(device.as_bytes().to_vec()),
                kind: Some("device"),
            },
        }
    }
}

impl From<Actor> for ActorColumns {
    fn from(actor: Actor) -> Self {
        Self::from(Some(actor))
    }
}

/// Reads `ACTOR(p) NOT NULL` columns.
#[track_caller]
pub(crate) fn actor_from(
    kind: &str,
    device: Option<Vec<u8>>,
    entity: CatalogEntity,
    detail: &'static str,
) -> StoreResult<Actor> {
    match (kind, device) {
        ("master", None) => Ok(Actor::Master),
        ("device", Some(device)) => Ok(Actor::Device(DeviceId::from_bytes(bytes_from(
            device, entity, detail,
        )?))),
        _ => Err(corrupt(entity, detail)),
    }
}

/// Reads a fixed-size blob.
#[track_caller]
pub(crate) fn bytes_from<const N: usize>(
    value: Vec<u8>,
    entity: CatalogEntity,
    detail: &'static str,
) -> StoreResult<[u8; N]> {
    match value.try_into() {
        Ok(bytes) => Ok(bytes),
        Err(_) => Err(corrupt(entity, detail)),
    }
}

/// Reads an integer column into a narrower type.
#[track_caller]
pub(crate) fn int_from<T: TryFrom<i64>>(
    value: i64,
    entity: CatalogEntity,
    detail: &'static str,
) -> StoreResult<T> {
    match T::try_from(value) {
        Ok(value) => Ok(value),
        Err(_) => Err(corrupt(entity, detail)),
    }
}

/// Reads nullable `ACTOR(p)` columns.
#[track_caller]
pub(crate) fn optional_actor_from(
    kind: Option<&str>,
    device: Option<Vec<u8>>,
    entity: CatalogEntity,
    detail: &'static str,
) -> StoreResult<Option<Actor>> {
    match kind {
        Some(kind) => actor_from(kind, device, entity, detail).map(Some),
        None if device.is_none() => Ok(None),
        None => Err(corrupt(entity, detail)),
    }
}

/// Reads a nullable `*_at` column.
#[track_caller]
pub(crate) fn optional_time_from(
    millis: Option<i64>,
    entity: CatalogEntity,
    detail: &'static str,
) -> StoreResult<Option<Timestamp>> {
    match millis {
        Some(millis) => time_from(millis, entity, detail).map(Some),
        None => Ok(None),
    }
}

/// Encodes `last_resolved_by`: a tag byte, then the device id for a device.
pub(crate) fn resolved_by_bytes(actor: Actor) -> Vec<u8> {
    match actor {
        Actor::Master => vec![RESOLVED_BY_MASTER],
        Actor::Device(device) => {
            let mut bytes = Vec::with_capacity(33);
            bytes.push(RESOLVED_BY_DEVICE);
            bytes.extend_from_slice(device.as_bytes());
            bytes
        }
    }
}

/// Decodes `last_resolved_by`.
#[track_caller]
pub(crate) fn resolved_by_from(bytes: &[u8]) -> StoreResult<Actor> {
    let decoded = match bytes.split_first() {
        Some((&RESOLVED_BY_MASTER, [])) => Some(Actor::Master),
        Some((&RESOLVED_BY_DEVICE, device)) => <[u8; 32]>::try_from(device)
            .ok()
            .map(|device| Actor::Device(DeviceId::from_bytes(device))),
        _ => None,
    };
    decoded.ok_or_else(|| corrupt(CatalogEntity::Session, "last_resolved_by"))
}

/// Reads a `*_at` column.
#[track_caller]
pub(crate) fn time_from(
    millis: i64,
    entity: CatalogEntity,
    detail: &'static str,
) -> StoreResult<Timestamp> {
    Timestamp::from_unix_millis(millis).stored(entity, detail)
}
