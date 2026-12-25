//! Runtime errors to wire `Error` bodies (S3-2 §7.1). [`wire_error`] is the only mapping
//! from a runtime `ErrorKind` to a wire code; endpoint-originated codes use [`local`].
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use catalog::{CatalogEntity, CatalogLimit, Precondition, SessionActivity};
use id_base::ProjectId;
use master_runtime::{
    ErrorKind as RuntimeKind, RepoPathProblem, RuntimeCapacities, ScratchProblem,
    re_exports::EnvironmentProblem,
};
use observe_base::tracing::warn;
use protocol::{
    BusyScope, EnvironmentProblemW, ErrorDetail, InvalidRequestReason, Kind, LimitKind,
    NotFoundEntity, OpenEnum, PreconditionCurrent, SessionStatus, SubscriptionErrorReason,
    TimeoutOp, UnauthorizedReason, UnavailableWhat, WireError,
};
use session::{SessionEntity, SessionLimit, ValidationRule};
use session_runtime::{ErrorKind as SessionKind, RuntimeEntity};
use work_queue::{ErrorKind as QueueKind, QueueLimitKind};

use crate::wire::outbound::{
    approval_state, item_state_kind, live_status, plan_refusal, queue_actor, summary_choice_end,
};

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

/// Maps a catalog rule the endpoint checked itself, as [`wire_error`] would.
pub(crate) fn catalog_error(error: &catalog::Error, request: Kind) -> WireError {
    let (detail, message) = catalog(&error.kind(), request, None);
    if let ErrorDetail::Internal { incident } = detail {
        warn!(incident, kind = ?error.kind(), error = %error, "request failed internally");
    }
    let retry = matches!(detail, ErrorDetail::Busy { .. }).then_some(BUSY_RETRY_MS);
    local(&detail, message, retry)
}

/// Maps a refused staged-upload request (S3-2 §3.9). `max_upload` is the size bound.
pub(crate) fn upload_error(error: &crate::Error, max_upload: u64) -> WireError {
    use crate::{ErrorKind as Endpoint, UploadFault as Fault};
    let (detail, message) = match error.kind() {
        Endpoint::Upload { fault } => match fault {
            Fault::NotFound => (not_found(NotFoundEntity::UPLOAD), "upload not found"),
            Fault::Offset { received } => (
                precondition(&PreconditionCurrent::UploadOffset(received)),
                "chunk is not at the received offset",
            ),
            Fault::Incomplete => (
                precondition(&PreconditionCurrent::Incomplete),
                "upload is incomplete",
            ),
            Fault::DigestMismatch => (invalid("digest"), "upload does not match its digest"),
            Fault::TooLarge | Fault::QuotaExceeded => (
                ErrorDetail::ResourceLimit {
                    limit: LimitKind::UPLOAD_SIZE,
                    max: max_upload,
                },
                "upload is too large",
            ),
            Fault::Busy => (busy(BusyScope::STAGED_UPLOADS), "too many staged uploads"),
            Fault::Conflict => (
                ErrorDetail::IdempotencyConflict {
                    original_kind: Kind::PUT_BLOB_BEGIN,
                },
                "upload key was used for other content",
            ),
            Fault::Invalid => (invalid("data"), "invalid request"),
        },
        Endpoint::Invalid { field } => (invalid(field), "invalid request"),
        _ => internal_detail(),
    };
    if let ErrorDetail::Internal { incident } = detail {
        warn!(incident, kind = ?error.kind(), error = %error, "upload failed internally");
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
        RuntimeKind::RepositoryPath { problem } => repository_path(*problem),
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
        RuntimeKind::ModelCatalogUnavailable => (
            unavailable(UnavailableWhat::MODEL_CATALOG),
            "model catalogue is unavailable",
        ),
        RuntimeKind::Catalog { kind } => catalog(kind, request, existing),
        RuntimeKind::Environment { problem } => environment(*problem),
        RuntimeKind::Scratch { problem } => scratch(*problem),
        RuntimeKind::StaleRevision { current } => (
            precondition(&PreconditionCurrent::Revision(
                u32::try_from(current.get()).unwrap_or(u32::MAX),
            )),
            "revision is stale",
        ),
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
        Catalog::Conflict {
            entity: CatalogEntity::Environment,
            field: "identity",
        } => (
            not_found(NotFoundEntity::ENVIRONMENT),
            "the project has no such capture",
        ),
        // Another change won the race.
        Catalog::Conflict {
            entity: CatalogEntity::Environment,
            ..
        } => (busy(BusyScope::MASTER), "environment is changing"),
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
        SessionKind::SessionBusy { status } => (
            precondition(&PreconditionCurrent::SessionBusy(live_status(*status))),
            "session is busy",
        ),
        SessionKind::Archived => (
            precondition(&PreconditionCurrent::Archived),
            "session is archived",
        ),
        SessionKind::Session { kind } => session_store(kind, request, capacities),
        SessionKind::Queue { kind } => queue(kind, capacities),
        SessionKind::Timeout => (
            ErrorDetail::Timeout {
                op: TimeoutOp::STORE,
            },
            "store operation timed out",
        ),
        SessionKind::PlanRefused { reason } => (
            precondition(&plan_refusal(*reason)),
            "plan cannot be answered now",
        ),
        SessionKind::SummaryChoiceClosed { end, by } => (
            precondition(&summary_choice_end(*end, *by)),
            "question is closed",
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
        // The answer remembers a rule the master did not offer for this approval.
        Store::Validation {
            rule: ValidationRule::UnrememberedRule,
        } => (invalid("remember"), "rule was not offered"),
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

/// The text is fixed, so nothing the project's code printed can reach a client here.
fn environment(problem: EnvironmentProblem) -> (ErrorDetail, &'static str) {
    use EnvironmentProblem as Problem;
    let (code, message) = match problem {
        Problem::InvalidRequest => (
            EnvironmentProblemW::INVALID_REQUEST,
            "environment configuration is unusable",
        ),
        Problem::Unavailable => (
            EnvironmentProblemW::UNAVAILABLE,
            "nix is not available on the master",
        ),
        Problem::UnsupportedPlatform => (
            EnvironmentProblemW::UNSUPPORTED_PLATFORM,
            "the master's platform has no captured environments",
        ),
        Problem::UnsupportedVersion => (
            EnvironmentProblemW::UNSUPPORTED_VERSION,
            "the master's nix version is not supported",
        ),
        Problem::DirtySource => (
            EnvironmentProblemW::DIRTY_SOURCE,
            "a declared input differs from the current commit",
        ),
        Problem::UnpinnedSource => (
            EnvironmentProblemW::UNPINNED_SOURCE,
            "an input is not pinned to a commit",
        ),
        Problem::SourceChanged => (
            EnvironmentProblemW::SOURCE_CHANGED,
            "the declared inputs changed",
        ),
        Problem::TooLarge => (
            EnvironmentProblemW::TOO_LARGE,
            "the environment or its inputs are too large",
        ),
        Problem::Evaluation => (
            EnvironmentProblemW::EVALUATION,
            "nix could not build the environment",
        ),
        Problem::Secret => (
            EnvironmentProblemW::SECRET,
            "the environment holds a credential",
        ),
        Problem::TimedOut => (EnvironmentProblemW::TIMED_OUT, "nix or git took too long"),
        Problem::Cancelled => (EnvironmentProblemW::CANCELLED, "cancelled"),
        Problem::NotFound => (
            EnvironmentProblemW::NOT_KEPT,
            "the capture is not kept on the master",
        ),
        Problem::InvalidOutput | Problem::Cleanup | Problem::InUse | Problem::Io => {
            return internal_detail();
        }
    };
    (
        precondition(&PreconditionCurrent::Environment(code)),
        message,
    )
}

fn repository_path(problem: RepoPathProblem) -> (ErrorDetail, &'static str) {
    let (reason, message) = match problem {
        RepoPathProblem::Missing => (InvalidRequestReason::PATH_MISSING, "path does not exist"),
        RepoPathProblem::NotFolder => (
            InvalidRequestReason::PATH_NOT_FOLDER,
            "path is not a folder",
        ),
        RepoPathProblem::NotRepository => (
            InvalidRequestReason::PATH_NOT_REPOSITORY,
            "path is not a git repository",
        ),
        RepoPathProblem::InsideRepository => (
            InvalidRequestReason::PATH_INSIDE_REPOSITORY,
            "path is inside a git repository, not its top level",
        ),
        RepoPathProblem::InsideDataDir => (
            InvalidRequestReason::PATH_RESERVED,
            "path is inside the data directory",
        ),
        RepoPathProblem::Denied => (InvalidRequestReason::PATH_DENIED, "path is not readable"),
    };
    (
        ErrorDetail::InvalidRequest {
            field: String::from("repo_path"),
            reason,
        },
        message,
    )
}

fn scratch(problem: ScratchProblem) -> (ErrorDetail, &'static str) {
    let (reason, message) = match problem {
        ScratchProblem::Missing => {
            return (
                not_found(NotFoundEntity::SCRATCH_PATH),
                "path does not exist",
            );
        }
        ScratchProblem::Changed => {
            return (
                precondition(&PreconditionCurrent::FileChanged),
                "file changed while it was read",
            );
        }
        ScratchProblem::NotFolder => (
            InvalidRequestReason::PATH_NOT_FOLDER,
            "path is not a folder",
        ),
        ScratchProblem::IsFolder => (InvalidRequestReason::PATH_IS_FOLDER, "path is a folder"),
        ScratchProblem::NotFile => (
            InvalidRequestReason::PATH_NOT_FILE,
            "path is not a regular file",
        ),
        ScratchProblem::Outside => (
            InvalidRequestReason::PATH_OUTSIDE,
            "path leads out of the scratch folder",
        ),
        ScratchProblem::NotUtf8 => (
            InvalidRequestReason::PATH_NOT_UTF8,
            "a name that is not utf-8 cannot be read",
        ),
        ScratchProblem::Denied => (InvalidRequestReason::PATH_DENIED, "path is not readable"),
    };
    (
        ErrorDetail::InvalidRequest {
            field: String::from("path"),
            reason,
        },
        message,
    )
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
        CatalogEntity::ModelServer => NotFoundEntity::MODEL_SERVER,
        CatalogEntity::Environment => NotFoundEntity::ENVIRONMENT,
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
        RuntimeEntity::Plan => NotFoundEntity::PLAN,
        RuntimeEntity::SummaryChoice => NotFoundEntity::SUMMARY_CHOICE,
        RuntimeEntity::ContextRoot => NotFoundEntity::CONTEXT_ROOT,
    }
}

fn session_entity(entity: SessionEntity) -> NotFoundEntity {
    match entity {
        SessionEntity::Session => NotFoundEntity::SESSION,
        SessionEntity::Turn | SessionEntity::Message | SessionEntity::Block => NotFoundEntity::TURN,
        SessionEntity::Approval => NotFoundEntity::APPROVAL,
        SessionEntity::Plan => NotFoundEntity::PLAN,
        SessionEntity::WorkItem | SessionEntity::Attempt | SessionEntity::Workspace => {
            NotFoundEntity::ITEM
        }
        SessionEntity::Blob => NotFoundEntity::BLOB,
        SessionEntity::ToolCall => NotFoundEntity::TOOL_CALL,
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
        Precondition::CaptureRunning => PreconditionCurrent::CaptureRunning,
        // The caller's archived view is out of date.
        Precondition::ProjectOpen { current } => {
            PreconditionCurrent::Revision(u32::try_from(current.get()).unwrap_or(u32::MAX))
        }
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
