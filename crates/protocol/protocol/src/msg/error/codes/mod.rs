//! RPC error codes and their detail sub-codes (S3-2 §7.1).
use crate::prelude::*;

use crate::BoundReason;

open_code!(
    /// Top-level RPC error code.
    ErrorCode {
        INVALID_REQUEST = 1 => "invalid_request",
        INVALID_FRAME = 2 => "invalid_frame",
        UNSUPPORTED_MESSAGE = 3 => "unsupported_message",
        PAIRING_REQUIRED = 4 => "pairing_required",
        UNAUTHORIZED = 5 => "unauthorized",
        NOT_FOUND = 6 => "not_found",
        PRECONDITION_FAILED = 7 => "precondition_failed",
        IDEMPOTENCY_CONFLICT = 8 => "idempotency_conflict",
        RESOURCE_LIMIT = 9 => "resource_limit",
        BUSY = 10 => "busy",
        UNAVAILABLE = 11 => "unavailable",
        SUBSCRIPTION_ERROR = 12 => "subscription_error",
        CANCELLED = 13 => "cancelled",
        TIMEOUT = 14 => "timeout",
        INTERNAL = 15 => "internal",
    }
);
open_code!(
    /// `invalid_request.reason`.
    InvalidRequestReason {
        TOO_SHORT = 1 => "too_short",
        TOO_LONG = 2 => "too_long",
        TOO_MANY = 3 => "too_many",
        OUT_OF_RANGE = 4 => "out_of_range",
        MALFORMED = 5 => "malformed",
        PATH_MISSING = 6 => "path_missing",
        PATH_NOT_FOLDER = 7 => "path_not_folder",
        PATH_NOT_REPOSITORY = 8 => "path_not_repository",
        PATH_INSIDE_REPOSITORY = 9 => "path_inside_repository",
        PATH_RESERVED = 10 => "path_reserved",
        PATH_DENIED = 11 => "path_denied",
        PATH_IS_FOLDER = 12 => "path_is_folder",
        PATH_NOT_FILE = 13 => "path_not_file",
        PATH_OUTSIDE = 14 => "path_outside",
        PATH_NOT_UTF8 = 15 => "path_not_utf8",
    }
);
open_code!(
    /// `invalid_frame.reason`.
    InvalidFrameReason {
        LENGTH = 1 => "length",
        RESERVED_FLAGS = 2 => "reserved_flags",
        BODY_DECODE = 3 => "body_decode",
        TRAILING_BYTES = 4 => "trailing_bytes",
        UNEXPECTED_KIND = 5 => "unexpected_kind",
        OVERSIZE = 6 => "oversize",
    }
);
open_code!(
    /// `unauthorized.reason`.
    UnauthorizedReason {
        REVOKED = 1 => "revoked",
        UNKNOWN_DEVICE = 2 => "unknown_device",
        PAIRING_REJECTED = 3 => "pairing_rejected",
    }
);
open_code!(
    /// `not_found.entity`.
    NotFoundEntity {
        SESSION = 1 => "session",
        PROJECT = 2 => "project",
        ITEM = 3 => "item",
        TURN = 4 => "turn",
        APPROVAL = 5 => "approval",
        BLOB = 6 => "blob",
        PROFILE = 7 => "profile",
        DEVICE = 8 => "device",
        INVITE = 9 => "invite",
        UPLOAD = 10 => "upload",
        SUBSCRIPTION = 11 => "subscription",
        TOOL_CALL = 12 => "tool_call",
        ENVIRONMENT = 13 => "environment",
        PLAN = 14 => "plan",
        SCRATCH_PATH = 15 => "scratch_path",
        CONTEXT_ROOT = 16 => "context_root",
        MODEL_SERVER = 17 => "model_server",
        SUMMARY_CHOICE = 18 => "summary_choice",
    }
);
open_code!(
    /// `resource_limit.limit`.
    LimitKind {
        QUEUE_ITEMS = 1 => "queue_items",
        QUEUE_BYTES = 2 => "queue_bytes",
        UPLOAD_SIZE = 3 => "upload_size",
        ACTIVE_INVITES = 4 => "active_invites",
        SESSIONS = 5 => "sessions",
        SUBSCRIPTIONS = 6 => "subscriptions",
    }
);
open_code!(
    /// `busy.scope`.
    BusyScope {
        CONNECTION_INFLIGHT = 1 => "connection_inflight",
        SESSION_INBOX = 2 => "session_inbox",
        MASTER = 3 => "master",
        BLOCKING_POOL = 4 => "blocking_pool",
        PAIRING_THROTTLE = 5 => "pairing_throttle",
        STAGED_UPLOADS = 6 => "staged_uploads",
    }
);
open_code!(
    /// `unavailable.what`.
    UnavailableWhat {
        SESSION = 1 => "session",
        FEATURE = 2 => "feature",
        SHUTTING_DOWN = 3 => "shutting_down",
        MODEL_CATALOG = 4 => "model_catalog",
    }
);
open_code!(
    /// `subscription_error.reason`.
    SubscriptionErrorReason {
        CURSOR_MISMATCH = 1 => "cursor_mismatch",
        TOO_MANY = 2 => "too_many",
        TARGET_GONE = 3 => "target_gone",
        DUPLICATE_SUB = 4 => "duplicate_sub",
    }
);
open_code!(
    /// `timeout.op`.
    TimeoutOp { REQUEST = 1 => "request", STORE = 2 => "store" }
);

impl From<BoundReason> for InvalidRequestReason {
    fn from(reason: BoundReason) -> Self {
        match reason {
            BoundReason::TooShort => Self::TOO_SHORT,
            BoundReason::TooLong => Self::TOO_LONG,
            BoundReason::TooMany => Self::TOO_MANY,
            BoundReason::OutOfRange => Self::OUT_OF_RANGE,
            BoundReason::Malformed => Self::MALFORMED,
        }
    }
}
