//! The runtime `ErrorKind` to wire code table (S3-2 §7.3 row 5): specific codes, never a
//! coarse `internal` for a classifiable failure.

use catalog::{CatalogEntity, CatalogLimit, Precondition};
use id_base::{ItemId, ProjectId};
use master_runtime::{ErrorKind as Runtime, RuntimeCapacities};
use protocol::{
    BusyScope, ErrorCode, ErrorDetail, Kind, NotFoundEntity, PreconditionCurrent,
    SubscriptionErrorReason, UnauthorizedReason, UnavailableWhat,
};
use session_runtime::{ErrorKind as Session, Inbox, RuntimeEntity};
use work_queue::{ItemRevision, QueueLimitKind, StateKind};

fn map(kind: Runtime, request: Kind) -> (ErrorCode, Option<ErrorDetail>) {
    let error = master_runtime::Error::new(kind, "runtime failure with private detail");
    let wire = hn_code_master_endpoint::wire_error(&error, request, None, capacities());
    assert!(
        !wire.message.contains("private"),
        "runtime messages never reach the wire"
    );
    assert_eq!(wire.message, wire.message.to_lowercase());
    (wire.code, wire.detail().unwrap())
}

fn capacities() -> RuntimeCapacities {
    RuntimeCapacities {
        max_executing_sessions: 16,
        process_slots: 8,
        max_queue_items: 256,
        max_queue_bytes: 8 * 1024 * 1024,
    }
}

fn catalog(kind: catalog::ErrorKind) -> Runtime {
    Runtime::Catalog { kind }
}

fn session(kind: Session) -> Runtime {
    Runtime::Session { kind }
}

#[test]
fn runtime_error_kinds_map_to_specific_wire_codes() {
    let request = Kind::ENQUEUE_TURN;
    let cases: Vec<(Runtime, ErrorCode)> = vec![
        (
            Runtime::Invalid { field: "title" },
            ErrorCode::INVALID_REQUEST,
        ),
        (
            Runtime::RepositoryPath {
                problem: master_runtime::RepoPathProblem::NotRepository,
            },
            ErrorCode::INVALID_REQUEST,
        ),
        (Runtime::SessionUnavailable, ErrorCode::UNAVAILABLE),
        (Runtime::Busy, ErrorCode::BUSY),
        (Runtime::ShuttingDown, ErrorCode::UNAVAILABLE),
        (Runtime::Timeout, ErrorCode::TIMEOUT),
        (Runtime::Io, ErrorCode::INTERNAL),
        (Runtime::Entropy, ErrorCode::INTERNAL),
        (Runtime::Provider, ErrorCode::INTERNAL),
        (Runtime::Internal, ErrorCode::INTERNAL),
        (
            catalog(catalog::ErrorKind::NotFound {
                entity: CatalogEntity::Project,
            }),
            ErrorCode::NOT_FOUND,
        ),
        (
            catalog(catalog::ErrorKind::IdempotencyConflict),
            ErrorCode::IDEMPOTENCY_CONFLICT,
        ),
        (
            catalog(catalog::ErrorKind::PreconditionFailed {
                reason: Precondition::ProjectArchived,
            }),
            ErrorCode::PRECONDITION_FAILED,
        ),
        (
            catalog(catalog::ErrorKind::LimitExceeded {
                limit: CatalogLimit::Invites,
            }),
            ErrorCode::RESOURCE_LIMIT,
        ),
        (
            catalog(catalog::ErrorKind::DeviceRevoked),
            ErrorCode::UNAUTHORIZED,
        ),
        (catalog(catalog::ErrorKind::Database), ErrorCode::INTERNAL),
        (
            session(Session::Busy { inbox: Inbox::Work }),
            ErrorCode::BUSY,
        ),
        (
            session(Session::NotFound {
                entity: RuntimeEntity::Item,
            }),
            ErrorCode::NOT_FOUND,
        ),
        (
            session(Session::IdempotencyConflict),
            ErrorCode::IDEMPOTENCY_CONFLICT,
        ),
        (
            session(Session::CursorMismatch),
            ErrorCode::SUBSCRIPTION_ERROR,
        ),
        (
            session(Session::Unsupported {
                feature: "workspace",
            }),
            ErrorCode::UNAVAILABLE,
        ),
        (
            session(Session::Precondition {
                state: StateKind::Succeeded,
            }),
            ErrorCode::PRECONDITION_FAILED,
        ),
        (
            session(Session::Queue {
                kind: work_queue::ErrorKind::QueueLimit {
                    limit: QueueLimitKind::Items,
                },
            }),
            ErrorCode::RESOURCE_LIMIT,
        ),
        (
            session(Session::Queue {
                kind: work_queue::ErrorKind::StaleRevision {
                    expected: ItemRevision::INITIAL,
                    current: ItemRevision::new(3).unwrap(),
                },
            }),
            ErrorCode::PRECONDITION_FAILED,
        ),
        (
            session(Session::Queue {
                kind: work_queue::ErrorKind::ItemNotFound {
                    item: ItemId::from_bytes([1; 16]),
                },
            }),
            ErrorCode::NOT_FOUND,
        ),
        (session(Session::Timeout), ErrorCode::TIMEOUT),
        (session(Session::Internal), ErrorCode::INTERNAL),
    ];
    for (kind, expected) in cases {
        let (code, detail) = map(kind.clone(), request);
        assert_eq!(code, expected, "{kind:?}");
        assert!(detail.is_some(), "{kind:?} has a typed detail");
    }
}

#[test]
fn details_distinguish_not_found_conflict_and_precondition() {
    let (_, detail) = map(
        session(Session::NotFound {
            entity: RuntimeEntity::Session,
        }),
        Kind::STOP,
    );
    assert_eq!(
        detail,
        Some(ErrorDetail::NotFound {
            entity: NotFoundEntity::SESSION
        })
    );
    let (_, detail) = map(
        session(Session::NotFound {
            entity: RuntimeEntity::Plan,
        }),
        Kind::STOP,
    );
    assert_eq!(
        detail,
        Some(ErrorDetail::NotFound {
            entity: NotFoundEntity::PLAN
        })
    );
    let (_, detail) = map(session(Session::IdempotencyConflict), Kind::STOP);
    assert_eq!(
        detail,
        Some(ErrorDetail::IdempotencyConflict {
            original_kind: Kind::STOP
        })
    );
    let (_, detail) = map(
        session(Session::Queue {
            kind: work_queue::ErrorKind::StaleRevision {
                expected: ItemRevision::INITIAL,
                current: ItemRevision::new(3).unwrap(),
            },
        }),
        Kind::MOVE_QUEUE_ITEM,
    );
    assert_eq!(
        detail,
        Some(ErrorDetail::PreconditionFailed {
            current: PreconditionCurrent::Revision(3).to_open().unwrap()
        })
    );
    let (_, detail) = map(
        session(Session::Busy { inbox: Inbox::Work }),
        Kind::ENQUEUE_TURN,
    );
    assert_eq!(
        detail,
        Some(ErrorDetail::Busy {
            scope: BusyScope::SESSION_INBOX
        })
    );
    let (_, detail) = map(session(Session::CursorMismatch), Kind::SUBSCRIBE_SESSION);
    assert_eq!(
        detail,
        Some(ErrorDetail::SubscriptionError {
            reason: SubscriptionErrorReason::CURSOR_MISMATCH
        })
    );
    let (_, detail) = map(Runtime::ShuttingDown, Kind::LIST_PROJECTS);
    assert_eq!(
        detail,
        Some(ErrorDetail::Unavailable {
            what: UnavailableWhat::SHUTTING_DOWN
        })
    );
}

#[test]
fn queue_resource_limit_uses_configured_runtime_capacity() {
    let error = master_runtime::Error::new(
        session(Session::Queue {
            kind: work_queue::ErrorKind::QueueLimit {
                limit: QueueLimitKind::Items,
            },
        }),
        "queue limit",
    );
    let wire = hn_code_master_endpoint::wire_error(
        &error,
        Kind::ENQUEUE_TURN,
        None,
        RuntimeCapacities {
            max_executing_sessions: 3,
            process_slots: 5,
            max_queue_items: 7,
            max_queue_bytes: 1234,
        },
    );
    assert_eq!(
        wire.detail().unwrap(),
        Some(ErrorDetail::ResourceLimit {
            limit: protocol::LimitKind::QUEUE_ITEMS,
            max: 7,
        })
    );
}

#[test]
fn every_pair_failure_reads_as_the_uniform_pairing_rejected() {
    for kind in [
        catalog::ErrorKind::NotFound {
            entity: CatalogEntity::Invite,
        },
        catalog::ErrorKind::Conflict {
            entity: CatalogEntity::Device,
            field: "static_pub",
        },
    ] {
        let (code, detail) = map(catalog(kind), Kind::PAIR);
        assert_eq!(code, ErrorCode::UNAUTHORIZED);
        assert_eq!(
            detail,
            Some(ErrorDetail::Unauthorized {
                reason: UnauthorizedReason::PAIRING_REJECTED
            })
        );
    }
}

#[test]
fn a_repository_conflict_names_the_registered_project() {
    let project = ProjectId::from_bytes([5; 16]);
    let error = master_runtime::Error::new(
        catalog(catalog::ErrorKind::Conflict {
            entity: CatalogEntity::Project,
            field: "repo_path",
        }),
        "conflict",
    );
    let wire = hn_code_master_endpoint::wire_error(
        &error,
        Kind::REGISTER_PROJECT,
        Some(project),
        capacities(),
    );
    assert_eq!(
        wire.detail().unwrap(),
        Some(ErrorDetail::PreconditionFailed {
            current: PreconditionCurrent::AlreadyRegistered(project)
                .to_open()
                .unwrap()
        })
    );
}
