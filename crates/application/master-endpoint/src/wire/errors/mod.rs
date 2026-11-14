//! Runtime errors to wire `Error` bodies (S3-2 §7.1). [`wire_error`] is the only mapping
//! from a runtime `ErrorKind` to a wire code; endpoint-originated codes use [`local`].
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use catalog::{CatalogEntity, CatalogLimit, Precondition, SessionActivity};
use id_base::ProjectId;
use master_runtime::{ErrorKind as RuntimeKind, RuntimeCapacities};
use observe_base::tracing::warn;
use protocol::{
    BusyScope, ErrorDetail, InvalidRequestReason, Kind, LimitKind, NotFoundEntity, OpenEnum,
    PreconditionCurrent, SessionStatus, SubscriptionErrorReason, TimeoutOp, UnauthorizedReason,
    UnavailableWhat, WireError,
};
use session::{SessionEntity, SessionLimit};
use session_runtime::{ErrorKind as SessionKind, RuntimeEntity};
use work_queue::{ErrorKind as QueueKind, QueueLimitKind};

use crate::wire::outbound::{approval_state, item_state_kind, queue_actor};

/// Retry hint for `busy` answers.
const BUSY_RETRY_MS: u32 = 1_000;
/// Most active invites (S3-2 §3.2).
const MAX_ACTIVE_INVITES: u64 = 16;

/// Maps a runtime error to the wire `Error` answering a request of kind `request`.
///
/// `existing` names the project a `RegisterProject` collided with, when the caller looked
/// it up. `capacities` supplies the configured queue bounds for resource-limit details.
/// Durable outcomes never pass through here (S3-2 §7.2). A `Pair` failure on an unknown,
/// used or expired invite is the uniform `unauthorized{pairing_rejected}`. Messages are
/// fixed, lowercase and safe; the runtime message is logged, never sent.
pub fn wire_error(
    error: &master_runtime::Error,
    request: Kind,
    existing: Option<ProjectId>,
    capacities: RuntimeCapacities,
) -> WireError {
    let (detail, message) = classify(&error.kind(), request, existing, capacities);
    if let ErrorDetail::Internal { incident } = detail {
        warn!(incident, kind = ?error.kind(), error = %error, "request failed internally");
    }
    let retry = matches!(detail, ErrorDetail::Busy { .. }).then_some(BUSY_RETRY_MS);
    local(&detail, message, retry)
}

/// Builds an endpoint-originated `Error` body.
pub(crate) fn local(detail: &ErrorDetail, message: &str, retry_after_ms: Option<u32>) -> WireError {
    WireError::new(detail, message, retry_after_ms).unwrap_or_else(|_unencodable| fallback())
}

/// Builds the endpoint's standard malformed-request error.
pub(crate) fn malformed_request(field: &str) -> WireError {
    local(
        &ErrorDetail::InvalidRequest {
            field: field.to_owned(),
            reason: InvalidRequestReason::MALFORMED,
        },
        "invalid request",
        None,
    )
}

/// An `internal` error with a fresh incident id, logged under that id.
pub(crate) fn internal(context: &str) -> WireError {
    let incident = incident();
    warn!(incident, context, "request failed internally");
    local(&ErrorDetail::Internal { incident }, "internal error", None)
}

fn fallback() -> WireError {
    // Postcard of `0_u64` is one zero byte; no encoder is involved.
    WireError {
        code: protocol::ErrorCode::INTERNAL,
        message: String::from("internal error"),
        retry_after_ms: None,
        detail: OpenEnum {
            tag: protocol::ErrorCode::INTERNAL.get(),
            body: protocol::WireBytes::new(vec![0]),
        },
    }
}

fn incident() -> u64 {
    id_base::EventId::random()
        .map(|id| {
            let mut bytes = [0_u8; 8];
            for (target, source) in bytes.iter_mut().zip(id.as_bytes()) {
                *target = *source;
            }
            u64::from_be_bytes(bytes)
        })
        .unwrap_or_default()
}

fn classify(
    kind: &RuntimeKind,
    request: Kind,
    existing: Option<ProjectId>,
    capacities: RuntimeCapacities,
) -> (ErrorDetail, &'static str) {
    match kind {
        RuntimeKind::Invalid { field } => (invalid(field), "invalid request"),
        RuntimeKind::NotRepository => (invalid("repo_path"), "path is not a git repository"),
        RuntimeKind::SessionUnavailable => (
            unavailable(UnavailableWhat::SESSION),
            "session is unavailable",
        ),
        RuntimeKind::Busy => (busy(BusyScope::MASTER), "master is busy"),
        RuntimeKind::ShuttingDown => (
            unavailable(UnavailableWhat::SHUTTING_DOWN),
            "master is shutting down",
        ),
        RuntimeKind::Timeout => (
            ErrorDetail::Timeout {
                op: TimeoutOp::STORE,
            },
            "store operation timed out",
        ),
        RuntimeKind::Catalog { kind } => catalog(kind, request, existing),
        RuntimeKind::Session { kind } => session_runtime(kind, request, capacities),
        RuntimeKind::SessionStore { kind } => session_store(kind, request, capacities),
        RuntimeKind::InsecurePermissions
        | RuntimeKind::DataDirLocked
        | RuntimeKind::IdentityMismatch
        | RuntimeKind::Io
        | RuntimeKind::Entropy
        | RuntimeKind::KeyStore { .. }
        | RuntimeKind::MissingActiveSecret
        | RuntimeKind::Provider
        | RuntimeKind::Internal => internal_detail(),
    }
}

fn catalog(
    kind: &catalog::ErrorKind,
    request: Kind,
    existing: Option<ProjectId>,
) -> (ErrorDetail, &'static str) {
    use catalog::ErrorKind as Catalog;
    if request == Kind::PAIR {
        match kind {
            Catalog::NotFound { .. }
            | Catalog::Conflict { .. }
            | Catalog::Invalid { .. }
            | Catalog::DeviceRevoked => {
                return (
                    ErrorDetail::Unauthorized {
                        reason: UnauthorizedReason::PAIRING_REJECTED,
                    },
                    "pairing rejected",
                );
            }
            _ => {}
        }
    }
    match kind {
        Catalog::Invalid { field } => (invalid(field), "invalid request"),
        Catalog::Conflict {
            entity: CatalogEntity::Project,
            field: "repo_path",
        } => match existing {
            Some(project) => (
                precondition(&PreconditionCurrent::AlreadyRegistered(project)),
                "repository is already registered",
            ),
            None => (invalid("repo_path"), "repository is already registered"),
        },
        Catalog::Conflict { .. } => (
            precondition(&PreconditionCurrent::NameTaken),
            "name is taken",
        ),
        Catalog::IdempotencyConflict => (
            ErrorDetail::IdempotencyConflict {
                original_kind: request,
            },
            "idempotency key was used for another command",
        ),
        Catalog::NotFound { entity } => (not_found(catalog_entity(*entity)), "not found"),
        Catalog::PreconditionFailed { reason } => (
            precondition(&catalog_precondition(*reason)),
            "precondition failed",
        ),
        Catalog::LimitExceeded {
            limit: CatalogLimit::Invites,
        } => (
            ErrorDetail::ResourceLimit {
                limit: LimitKind::ACTIVE_INVITES,
                max: MAX_ACTIVE_INVITES,
            },
            "too many active invites",
        ),
        Catalog::DeviceRevoked => (
            ErrorDetail::Unauthorized {
                reason: UnauthorizedReason::REVOKED,
            },
            "device is revoked",
        ),
        Catalog::SessionUnavailable => (
            unavailable(UnavailableWhat::SESSION),
            "session is unavailable",
        ),
        Catalog::Busy => (busy(BusyScope::MASTER), "master is busy"),
        Catalog::IdentityMismatch
        | Catalog::Database
        | Catalog::Io
        | Catalog::Corrupt { .. }
        | Catalog::SchemaMismatch
        | Catalog::Misconfigured => internal_detail(),
    }
}

fn session_runtime(
    kind: &SessionKind,
    request: Kind,
    capacities: RuntimeCapacities,
) -> (ErrorDetail, &'static str) {
    match kind {
        SessionKind::Busy { .. } => (busy(BusyScope::SESSION_INBOX), "session is busy"),
        SessionKind::Unavailable | SessionKind::FenceLost => (
            unavailable(UnavailableWhat::SESSION),
            "session is unavailable",
        ),
        SessionKind::NotFound { entity } => (not_found(runtime_entity(*entity)), "not found"),
        SessionKind::IdempotencyConflict => (
            ErrorDetail::IdempotencyConflict {
                original_kind: request,
            },
            "idempotency key was used for another command",
        ),
        SessionKind::InvalidRequest { field } => (invalid(field), "invalid request"),
        SessionKind::Unsupported { .. } => {
            (unavailable(UnavailableWhat::FEATURE), "not supported yet")
        }
        SessionKind::CursorMismatch => (
            ErrorDetail::SubscriptionError {
                reason: SubscriptionErrorReason::CURSOR_MISMATCH,
            },
            "cursor does not match the session",
        ),
        SessionKind::Precondition { state } => (
            precondition(&PreconditionCurrent::ItemState(item_state_kind(*state))),
            "item is not in a valid state",
        ),
        SessionKind::ApprovalResolved { outcome, by } => (
            precondition(&PreconditionCurrent::ApprovalResolved {
                outcome: approval_state(*outcome),
                by: by.map(queue_actor),
            }),
            "approval is already resolved",
        ),
        SessionKind::WorkspaceBusy => (busy(BusyScope::MASTER), "workspace is busy"),
        SessionKind::Session { kind } => session_store(kind, request, capacities),
        SessionKind::Queue { kind } => queue(kind, capacities),
        SessionKind::Timeout => (
            ErrorDetail::Timeout {
                op: TimeoutOp::STORE,
            },
            "store operation timed out",
        ),
        SessionKind::Port
        | SessionKind::Workspace
        | SessionKind::Blob
        | SessionKind::Entropy
        | SessionKind::Internal => internal_detail(),
    }
}

fn session_store(
    kind: &session::ErrorKind,
    request: Kind,
    capacities: RuntimeCapacities,
) -> (ErrorDetail, &'static str) {
    use session::ErrorKind as Store;
    match kind {
        Store::InvalidValue { field } => (invalid(field), "invalid request"),
        Store::NotFound { entity } => (not_found(session_entity(*entity)), "not found"),
        Store::IdempotencyConflict => (
            ErrorDetail::IdempotencyConflict {
                original_kind: request,
            },
            "idempotency key was used for another command",
        ),
        Store::LimitExceeded {
            limit: SessionLimit::Queue,
        } => (
            ErrorDetail::ResourceLimit {
                limit: LimitKind::QUEUE_ITEMS,
                max: u64::from(capacities.max_queue_items),
            },
            "queue is full",
        ),
        Store::Queue { kind } => queue(kind, capacities),
        Store::Busy => (busy(BusyScope::SESSION_INBOX), "session is busy"),
        _ => internal_detail(),
    }
}

fn queue(kind: &QueueKind, capacities: RuntimeCapacities) -> (ErrorDetail, &'static str) {
    match kind {
        QueueKind::InvalidValue { field } | QueueKind::InvalidItem { field } => {
            (invalid(field), "invalid request")
        }
        QueueKind::ItemNotFound { .. } => (not_found(NotFoundEntity::ITEM), "item not found"),
        QueueKind::StaleRevision { current, .. } => (
            precondition(&PreconditionCurrent::Revision(current.get())),
            "item revision is stale",
        ),
        QueueKind::NotQueued { state, .. }
        | QueueKind::NotRetryable { state, .. }
        | QueueKind::InvalidAnchor { state, .. } => (
            precondition(&PreconditionCurrent::ItemState(item_state_kind(*state))),
            "item is not in a valid state",
        ),
        QueueKind::AnchorNotInLane { .. } => (
            precondition(&PreconditionCurrent::LaneMismatch),
            "anchor is in another lane",
        ),
        QueueKind::KindMismatch { .. } => (invalid("kind"), "item kind does not match"),
        QueueKind::QueueLimit { limit } => (
            ErrorDetail::ResourceLimit {
                limit: match limit {
                    QueueLimitKind::Items => LimitKind::QUEUE_ITEMS,
                    QueueLimitKind::Bytes => LimitKind::QUEUE_BYTES,
                },
                max: match limit {
                    QueueLimitKind::Items => u64::from(capacities.max_queue_items),
                    QueueLimitKind::Bytes => capacities.max_queue_bytes,
                },
            },
            "queue is full",
        ),
        QueueKind::ResourceBusy { .. } => (busy(BusyScope::SESSION_INBOX), "session is busy"),
        QueueKind::InvalidTransition { .. }
        | QueueKind::DuplicateItem { .. }
        | QueueKind::NotLaneHead { .. }
        | QueueKind::NotRecoverable { .. } => internal_detail(),
    }
}

fn invalid(field: &str) -> ErrorDetail {
    ErrorDetail::InvalidRequest {
        field: field.to_owned(),
        reason: InvalidRequestReason::MALFORMED,
    }
}

fn busy(scope: BusyScope) -> ErrorDetail {
    ErrorDetail::Busy { scope }
}

fn unavailable(what: UnavailableWhat) -> ErrorDetail {
    ErrorDetail::Unavailable { what }
}

fn not_found(entity: NotFoundEntity) -> ErrorDetail {
    ErrorDetail::NotFound { entity }
}

fn precondition(current: &PreconditionCurrent) -> ErrorDetail {
    match current.to_open() {
        Ok(current) => ErrorDetail::PreconditionFailed { current },
        Err(_unencodable) => internal_detail().0,
    }
}

fn internal_detail() -> (ErrorDetail, &'static str) {
    (
        ErrorDetail::Internal {
            incident: incident(),
        },
        "internal error",
    )
}

fn catalog_entity(entity: CatalogEntity) -> NotFoundEntity {
    match entity {
        CatalogEntity::Project => NotFoundEntity::PROJECT,
        CatalogEntity::Session | CatalogEntity::Tombstone => NotFoundEntity::SESSION,
        CatalogEntity::Device => NotFoundEntity::DEVICE,
        CatalogEntity::Invite => NotFoundEntity::INVITE,
        CatalogEntity::Profile => NotFoundEntity::PROFILE,
        CatalogEntity::Master | CatalogEntity::Idempotency => NotFoundEntity::new(0),
    }
}

fn runtime_entity(entity: RuntimeEntity) -> NotFoundEntity {
    match entity {
        RuntimeEntity::Session => NotFoundEntity::SESSION,
        RuntimeEntity::Item => NotFoundEntity::ITEM,
        RuntimeEntity::Turn => NotFoundEntity::TURN,
        RuntimeEntity::Blob => NotFoundEntity::BLOB,
        RuntimeEntity::Approval => NotFoundEntity::APPROVAL,
    }
}

fn session_entity(entity: SessionEntity) -> NotFoundEntity {
    match entity {
        SessionEntity::Session => NotFoundEntity::SESSION,
        SessionEntity::Turn | SessionEntity::Message | SessionEntity::Block => NotFoundEntity::TURN,
        SessionEntity::Approval => NotFoundEntity::APPROVAL,
        SessionEntity::WorkItem | SessionEntity::Attempt => NotFoundEntity::ITEM,
        SessionEntity::Blob => NotFoundEntity::BLOB,
        SessionEntity::Workspace => NotFoundEntity::WORKTREE,
        _ => NotFoundEntity::new(0),
    }
}

fn catalog_precondition(reason: Precondition) -> PreconditionCurrent {
    match reason {
        Precondition::SessionBusy(activity) => {
            PreconditionCurrent::SessionBusy(activity_status(activity))
        }
        Precondition::SessionArchived => PreconditionCurrent::Archived,
        Precondition::ProjectArchived => PreconditionCurrent::ProjectArchived,
        Precondition::ActiveSessions { count } => PreconditionCurrent::ActiveSessions(count),
        Precondition::ProfileInUse { count } => PreconditionCurrent::InUse(count),
        Precondition::LastDevice => PreconditionCurrent::LastDevice,
    }
}

fn activity_status(activity: SessionActivity) -> SessionStatus {
    if activity.pending_approval {
        SessionStatus::AWAITING_APPROVAL
    } else if activity.running_or_stopping {
        SessionStatus::RUNNING
    } else {
        SessionStatus::QUEUED
    }
}
