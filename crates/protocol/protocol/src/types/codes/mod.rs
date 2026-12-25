//! Named open-code registries (append-only; S3-2 §3, S3-3 code table).
use crate::prelude::*;

pub use provider::*;

mod provider;

open_code!(
    /// The phase of a capture attempt.
    CapturePhaseW { IDLE = 1 => "idle", RUNNING = 2 => "running", FAILED = 3 => "failed" }
);
open_code!(
    /// Whether commands can use a project's environment.
    EnvironmentStatusW {
        BASELINE = 1 => "baseline",
        READY = 2 => "ready",
        UNAVAILABLE = 3 => "unavailable",
    }
);
open_code!(
    /// Why an environment could not be inspected, captured or activated.
    EnvironmentProblemW {
        INVALID_REQUEST = 1 => "invalid_request",
        UNAVAILABLE = 2 => "unavailable",
        UNSUPPORTED_PLATFORM = 3 => "unsupported_platform",
        UNSUPPORTED_VERSION = 4 => "unsupported_version",
        DIRTY_SOURCE = 5 => "dirty_source",
        UNPINNED_SOURCE = 6 => "unpinned_source",
        SOURCE_CHANGED = 7 => "source_changed",
        TOO_LARGE = 8 => "too_large",
        EVALUATION = 9 => "evaluation",
        SECRET = 10 => "secret",
        TIMED_OUT = 11 => "timed_out",
        CANCELLED = 12 => "cancelled",
        INTERRUPTED = 13 => "interrupted",
        NOT_KEPT = 14 => "not_kept",
        INTERNAL = 15 => "internal",
    }
);
open_code!(
    /// Session policy mode (D5.3).
    Mode { ASK = 1 => "ask", PLAN = 2 => "plan", AGENT = 3 => "agent" }
);
open_code!(
    /// Whether an action runs without asking first.
    Permission { ASK = 1 => "ask", ALLOW = 2 => "allow" }
);
open_code!(
    /// Core-derived session status (D3.3).
    SessionStatus {
        IDLE = 1 => "idle",
        QUEUED = 2 => "queued",
        RUNNING = 3 => "running",
        AWAITING_APPROVAL = 4 => "awaiting_approval",
        ERROR = 5 => "error",
        AWAITING_CHOICE = 6 => "awaiting_choice",
    }
);
open_code!(
    /// Which model of a question writes the summary.
    SummaryWriterCode { OLD = 1 => "old", NEW = 2 => "new" }
);
open_code!(
    /// The queued work a question holds back.
    ChoiceWorkCode { MESSAGE = 1 => "message", SUMMARY = 2 => "summary" }
);
open_code!(
    /// How it is known that a conversation does not fit a model.
    ChoiceEvidenceCode { ESTIMATED = 1 => "estimated", REFUSED = 2 => "refused" }
);
open_code!(
    /// Why a question ended without an answer.
    WithdrawnReasonCode {
        MESSAGE_GONE = 1 => "message_gone",
        MODEL_CHANGED = 2 => "model_changed",
        CONVERSATION_CHANGED = 3 => "conversation_changed",
        FITS_NOW = 4 => "fits_now",
    }
);
open_code!(
    /// How much of the conversation the writer of a summary is given.
    SummaryMethodCode {
        WHOLE = 1 => "whole",
        TO_ANCHOR = 2 => "to_anchor",
        TRANSCRIPT = 3 => "transcript",
    }
);
open_code!(
    /// Why a model named by a question cannot be used.
    ModelUnusableCode {
        PROFILE_REMOVED = 1 => "profile_removed",
        SECRET_MISSING = 2 => "secret_missing",
        OTHER_MODEL = 3 => "other_model",
        INVALID_PROFILE = 4 => "invalid_profile",
    }
);
open_code!(
    /// Work-item state.
    ItemState {
        QUEUED = 1 => "queued",
        RUNNING = 2 => "running",
        STOPPING = 3 => "stopping",
        SUCCEEDED = 4 => "succeeded",
        FAILED = 5 => "failed",
        STOPPED = 6 => "stopped",
        INTERRUPTED = 7 => "interrupted",
        CANCELLED = 8 => "cancelled",
        DELIVERED = 9 => "delivered",
    }
);
open_code!(
    /// Durable failure class (S3-2 §7.2).
    FailureClass {
        PROVIDER_AUTH = 1 => "provider_auth",
        PROVIDER_RATE_LIMITED = 2 => "provider_rate_limited",
        PROVIDER_UNAVAILABLE = 3 => "provider_unavailable",
        PROVIDER_TIMEOUT = 4 => "provider_timeout",
        PROVIDER_INVALID_RESPONSE = 5 => "provider_invalid_response",
        PROVIDER_INVALID_REQUEST = 6 => "provider_invalid_request",
        CONTEXT_TOO_LARGE = 7 => "context_too_large",
        NO_PROFILE = 8 => "no_profile",
        TURN_BUDGET_EXCEEDED = 10 => "turn_budget_exceeded",
        WORKSPACE_ERROR = 11 => "workspace_error",
        WORKSPACE_BUSY = 12 => "workspace_busy",
        RESOURCE_BUSY = 13 => "resource_busy",
        INTERNAL = 14 => "internal",
        REJECTED = 15 => "rejected",
        PROVIDER_BILLING = 16 => "provider_billing",
        PROVIDER_MODEL_UNAVAILABLE = 17 => "provider_model_unavailable",
        OUTPUT_LIMIT = 18 => "output_limit",
        CONTENT_FILTER = 19 => "content_filter",
        SUMMARY_FAILED = 20 => "summary_failed",
    }
);
open_code!(
    /// Whether effects may have happened before an interruption.
    Effects { NONE = 1 => "none", POSSIBLE = 2 => "possible" }
);
open_code!(
    /// A tool effect class (S3-3 `Effect`).
    ToolEffect {
        READ_WORKSPACE = 1 => "read_workspace",
        WRITE_WORKSPACE = 2 => "write_workspace",
        RUN_PROCESS = 3 => "run_process",
        NETWORK = 4 => "network",
        EXTERNAL = 5 => "external",
        DELEGATES = 6 => "delegates",
    }
);
open_code!(
    /// Device kind given at pairing.
    DeviceKind { CLI = 1 => "cli", GUI = 2 => "gui", MOBILE = 3 => "mobile", OTHER = 4 => "other" }
);
open_code!(
    /// Why a peer said goodbye.
    GoodbyeReason {
        SHUTDOWN = 1 => "shutdown",
        REVOKED = 2 => "revoked",
        IDLE = 3 => "idle",
        PROTOCOL_ERROR = 4 => "protocol_error",
        CLIENT_CLOSING = 5 => "client_closing",
        REPLACED_BY_UPGRADE = 6 => "replaced_by_upgrade",
    }
);
open_code!(
    /// How a session got its title.
    TitleSource { AUTO = 1 => "auto", USER = 2 => "user", NONE = 3 => "none" }
);
open_code!(
    /// Provider reasoning effort.
    ReasoningLevel {
        LOW = 1 => "low",
        MEDIUM = 2 => "medium",
        HIGH = 3 => "high",
        MINIMAL = 4 => "minimal",
        XHIGH = 5 => "xhigh",
        MAX = 6 => "max",
    }
);
open_code!(
    /// Queue lane kind.
    LaneKind {
        CONTROL = 1 => "control",
        TURN = 2 => "turn",
        WORKSPACE = 3 => "workspace",
        BACKGROUND = 4 => "background",
        SUBAGENT = 5 => "subagent",
    }
);
open_code!(
    /// Work-item kind. Code 4 is reserved and never emitted (S4 R-05).
    ItemKind {
        TURN = 1 => "turn",
        REGENERATE = 2 => "regenerate",
        EDIT_AND_RESEND = 3 => "edit_and_resend",
        SET_POLICY = 5 => "set_policy",
        SET_ACTIVE_BRANCH = 6 => "set_active_branch",
        EXECUTE = 7 => "execute",
        GENERATE_TITLE = 10 => "generate_title",
        STOP = 11 => "stop",
        SET_TITLE = 12 => "set_title",
        CARRY_OUT_PLAN = 13 => "carry_out_plan",
        SUMMARISE = 14 => "summarise",
        SELECT_CONTEXT_ROOT = 15 => "select_context_root",
    }
);
open_code!(
    /// What the work on an accepted plan starts from.
    PlanStart { CONTINUE = 1 => "continue", FRESH = 2 => "fresh" }
);
open_code!(
    /// What was decided about a plan.
    PlanOutcome { ACCEPTED = 1 => "accepted", REJECTED = 2 => "rejected" }
);
open_code!(
    /// What a token count rests on.
    TokenBasisCode { REPORTED = 1 => "reported", ADJUSTED = 2 => "adjusted", ESTIMATED = 3 => "estimated" }
);
open_code!(
    /// How close the context is to its summary trigger.
    UsageLevelCode { PLENTY = 1 => "plenty", NEAR = 2 => "near", DUE = 3 => "due", FULL = 4 => "full" }
);
open_code!(
    /// State of one execution attempt.
    AttemptState { STARTED = 1 => "started", FINISHED = 2 => "finished" }
);
open_code!(
    /// Outcome of an approval response.
    ApprovalOutcome { APPROVED = 1 => "approved", DENIED = 2 => "denied" }
);
open_code!(
    /// A file's change in a diff.
    FileChangeW {
        ADDED = 1 => "added",
        MODIFIED = 2 => "modified",
        DELETED = 3 => "deleted",
        RENAMED = 4 => "renamed",
    }
);
open_code!(
    /// State of an approval in a listing.
    ApprovalState {
        PENDING = 1 => "pending",
        APPROVED = 2 => "approved",
        DENIED = 3 => "denied",
        TIMED_OUT = 4 => "timed_out",
        CANCELLED_BY_STOP = 5 => "cancelled_by_stop",
        INTERRUPTED = 6 => "interrupted",
    }
);
open_code!(
    /// Why a subscription was reset.
    ResetReason {
        LAGGED = 1 => "lagged",
        SOURCE_RESTARTED = 2 => "source_restarted",
        RESYNC_REQUIRED = 3 => "resync_required",
    }
);
open_code!(
    /// Why a subscription ended.
    EndReason {
        REPLAY_COMPLETE = 1 => "replay_complete",
        TARGET_GONE = 2 => "target_gone",
        REVOKED = 3 => "revoked",
        SHUTDOWN = 4 => "shutdown",
    }
);
open_code!(
    /// Content block kind.
    BlockKind { TEXT = 1 => "text", THINKING = 2 => "thinking" }
);
open_code!(
    /// Process output stream.
    OutputStream { STDOUT = 1 => "stdout", STDERR = 2 => "stderr" }
);
open_code!(
    /// Who goes next at a model server.
    QueueOrderCode { TO_END = 1 => "to_end", TAKE_TURNS = 2 => "take_turns" }
);
open_code!(
    /// What a running turn is doing.
    TurnPhase {
        WAITING_FOR_MODEL = 1 => "waiting_for_model",
        STREAMING = 2 => "streaming",
        RUNNING_TOOL = 3 => "running_tool",
        AWAITING_APPROVAL = 4 => "awaiting_approval",
        WAITING_FOR_WORKSPACE = 5 => "waiting_for_workspace",
        QUEUED_FOR_MODEL = 6 => "queued_for_model",
        STOPPING = 7 => "stopping",
        WAITING_FOR_RESOURCE = 8 => "waiting_for_resource",
    }
);
