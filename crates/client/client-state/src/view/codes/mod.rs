//! Open view codes: known values plus a preserved `Unknown`, never a decode failure.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module only declares codes"
)]
use crate::prelude::*;

pub use provider::{
    CatalogFreshness, DataCollection, FallbackPolicy, LocalModelListStatus, Modality, ModelParam,
    PageReset, ParameterPolicy, ProviderKind, Quantization, ReasoningBudgetSupport,
    ReasoningRequirement, ReasoningVisibility, Retention, SortBy, SortPartition, WindowSource,
};

/// Declares a view code from one table; values match the wire and event registries.
macro_rules! view_code {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $value:literal => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
        pub enum $name {
            $(
                #[doc = concat!("`", $text, "`.")]
                $variant,
            )+
            /// A registry value this build does not know.
            Unknown(u16),
        }

        impl $name {
            /// Maps a raw code; unknown values are kept.
            pub const fn from_code(code: u16) -> Self {
                match code {
                    $($value => Self::$variant,)+
                    other => Self::Unknown(other),
                }
            }

            /// The raw code.
            pub const fn code(self) -> u16 {
                match self {
                    $(Self::$variant => $value,)+
                    Self::Unknown(code) => code,
                }
            }

            /// The registry name for diagnostics and machine output. Use `code` to distinguish unknown codes.
            pub const fn wire_name(self) -> &'static str {
                match self {
                    $(Self::$variant => $text,)+
                    Self::Unknown(_) => "unknown",
                }
            }
        }

    };
}

// Declared after the macro so it can use `view_code!`.
mod provider;

view_code!(
    /// Session policy mode.
    Mode { Ask = 1 => "ask", Plan = 2 => "plan", Agent = 3 => "agent" }
);
view_code!(
    /// Whether an action runs without asking first.
    Permission { Ask = 1 => "ask", Allow = 2 => "allow" }
);
view_code!(
    /// Core-derived session status, shown as received.
    SessionStatus {
        Idle = 1 => "idle",
        Queued = 2 => "queued",
        Running = 3 => "running",
        AwaitingApproval = 4 => "awaiting_approval",
        Error = 5 => "error",
        AwaitingChoice = 6 => "awaiting_choice",
    }
);
view_code!(
    /// Which model of a question writes the summary.
    SummaryWriter { Old = 1 => "old", New = 2 => "new" }
);
view_code!(
    /// The queued work a question holds back.
    ChoiceWork { Message = 1 => "message", Summary = 2 => "summary" }
);
view_code!(
    /// How it is known that a conversation does not fit a model.
    ChoiceEvidence { Estimated = 1 => "estimated", Refused = 2 => "refused" }
);
view_code!(
    /// Why a question ended without an answer.
    WithdrawnReason {
        MessageGone = 1 => "message_gone",
        ModelChanged = 2 => "model_changed",
        ConversationChanged = 3 => "conversation_changed",
        FitsNow = 4 => "fits_now",
    }
);
view_code!(
    /// How much of the conversation the writer of a summary is given.
    SummaryMethod {
        Whole = 1 => "whole",
        ToAnchor = 2 => "to_anchor",
        Transcript = 3 => "transcript",
    }
);
view_code!(
    /// Where a session title came from.
    TitleSource { Auto = 1 => "auto", User = 2 => "user", None = 3 => "none" }
);
view_code!(
    /// Content block kind.
    BlockKind { Text = 1 => "text", Thinking = 2 => "thinking" }
);
view_code!(
    /// Why a turn was started.
    TurnOrigin {
        New = 1 => "new",
        Regenerate = 2 => "regenerate",
        Edit = 3 => "edit",
        Retry = 4 => "retry",
    }
);
view_code!(
    /// How a turn ended.
    TurnOutcome {
        Completed = 1 => "completed",
        Stopped = 2 => "stopped",
        Failed = 3 => "failed",
        Interrupted = 4 => "interrupted",
        CutOff = 5 => "cut_off",
    }
);
view_code!(
    /// Durable failure class; UIs derive their wording from it.
    FailureClass {
        ProviderAuth = 1 => "provider_auth",
        ProviderRateLimited = 2 => "provider_rate_limited",
        ProviderUnavailable = 3 => "provider_unavailable",
        ProviderTimeout = 4 => "provider_timeout",
        ProviderInvalidResponse = 5 => "provider_invalid_response",
        ProviderInvalidRequest = 6 => "provider_invalid_request",
        ContextTooLarge = 7 => "context_too_large",
        NoProfile = 8 => "no_profile",
        TurnBudgetExceeded = 10 => "turn_budget_exceeded",
        WorkspaceError = 11 => "workspace_error",
        WorkspaceBusy = 12 => "workspace_busy",
        ResourceBusy = 13 => "resource_busy",
        Internal = 14 => "internal",
        Rejected = 15 => "rejected",
        ProviderBilling = 16 => "provider_billing",
        ProviderModelUnavailable = 17 => "provider_model_unavailable",
        OutputLimit = 18 => "output_limit",
        ContentFilter = 19 => "content_filter",
        SummaryFailed = 20 => "summary_failed",
    }
);
view_code!(
    /// Whether effects may have happened before an interruption.
    Effects { None = 1 => "none", Possible = 2 => "possible" }
);
view_code!(
    /// Why a turn was interrupted.
    InterruptReason { Crash = 1 => "crash", Shutdown = 2 => "shutdown" }
);
view_code!(
    /// Why a block was aborted.
    BlockAbortReason {
        Interrupted = 1 => "interrupted",
        ProviderError = 2 => "provider_error",
        StoppedEmpty = 3 => "stopped_empty",
    }
);
view_code!(
    /// Who goes next at a model server.
    QueueOrder { ToEnd = 1 => "to_end", TakeTurns = 2 => "take_turns" }
);
view_code!(
    /// What a running turn is doing.
    TurnPhase {
        WaitingForModel = 1 => "waiting_for_model",
        Streaming = 2 => "streaming",
        RunningTool = 3 => "running_tool",
        AwaitingApproval = 4 => "awaiting_approval",
        WaitingForWorkspace = 5 => "waiting_for_workspace",
        QueuedForModel = 6 => "queued_for_model",
        Stopping = 7 => "stopping",
        WaitingForResource = 8 => "waiting_for_resource",
    }
);
view_code!(
    /// Work-item state.
    ItemState {
        Queued = 1 => "queued",
        Running = 2 => "running",
        Stopping = 3 => "stopping",
        Succeeded = 4 => "succeeded",
        Failed = 5 => "failed",
        Stopped = 6 => "stopped",
        Interrupted = 7 => "interrupted",
        Cancelled = 8 => "cancelled",
        Delivered = 9 => "delivered",
    }
);
view_code!(
    /// Work-item kind.
    ItemKind {
        Turn = 1 => "turn",
        Regenerate = 2 => "regenerate",
        EditAndResend = 3 => "edit_and_resend",
        SetPolicy = 5 => "set_policy",
        SetActiveBranch = 6 => "set_active_branch",
        Execute = 7 => "execute",
        GenerateTitle = 10 => "generate_title",
        Stop = 11 => "stop",
        SetTitle = 12 => "set_title",
        CarryOutPlan = 13 => "carry_out_plan",
        Summarise = 14 => "summarise",
        SelectContextRoot = 15 => "select_context_root",
    }
);
view_code!(
    /// Who or what asked for a summary.
    SummaryCause { Automatic = 1 => "automatic", Overflow = 2 => "overflow", Command = 3 => "command" }
);
view_code!(
    /// State of one execution attempt of a work item.
    AttemptState { Started = 1 => "started", Finished = 2 => "finished" }
);
view_code!(
    /// Queue lane kind.
    LaneKind {
        Control = 1 => "control",
        Turn = 2 => "turn",
        Workspace = 3 => "workspace",
        Background = 4 => "background",
        Subagent = 5 => "subagent",
    }
);
view_code!(
    /// Device kind given at pairing.
    DeviceKind { Cli = 1 => "cli", Gui = 2 => "gui", Mobile = 3 => "mobile", Other = 4 => "other" }
);
view_code!(
    /// Provider reasoning effort.
    ReasoningLevel {
        Low = 1 => "low",
        Medium = 2 => "medium",
        High = 3 => "high",
        Minimal = 4 => "minimal",
        XHigh = 5 => "xhigh",
        Max = 6 => "max",
    }
);
view_code!(
    /// A tool effect class.
    ToolEffect {
        ReadWorkspace = 1 => "read_workspace",
        WriteWorkspace = 2 => "write_workspace",
        RunProcess = 3 => "run_process",
        Network = 4 => "network",
        External = 5 => "external",
        Delegates = 6 => "delegates",
    }
);
view_code!(
    /// Top-level RPC error code.
    RpcCode {
        InvalidRequest = 1 => "invalid_request",
        InvalidFrame = 2 => "invalid_frame",
        UnsupportedMessage = 3 => "unsupported_message",
        PairingRequired = 4 => "pairing_required",
        Unauthorized = 5 => "unauthorized",
        NotFound = 6 => "not_found",
        PreconditionFailed = 7 => "precondition_failed",
        IdempotencyConflict = 8 => "idempotency_conflict",
        ResourceLimit = 9 => "resource_limit",
        Busy = 10 => "busy",
        Unavailable = 11 => "unavailable",
        SubscriptionError = 12 => "subscription_error",
        Cancelled = 13 => "cancelled",
        Timeout = 14 => "timeout",
        Internal = 15 => "internal",
    }
);
view_code!(
    /// What a scratch entry is.
    ScratchKind {
        File = 1 => "file",
        Folder = 2 => "folder",
        Link = 3 => "link",
        Other = 4 => "other",
    }
);
view_code!(
    /// What an RPC found missing.
    NotFoundEntity {
        Session = 1 => "session",
        Project = 2 => "project",
        Item = 3 => "item",
        Turn = 4 => "turn",
        Approval = 5 => "approval",
        Blob = 6 => "blob",
        Profile = 7 => "profile",
        Device = 8 => "device",
        Invite = 9 => "invite",
        Upload = 10 => "upload",
        Subscription = 11 => "subscription",
        ToolCall = 12 => "tool_call",
        Environment = 13 => "environment",
        Plan = 14 => "plan",
        ContextRoot = 16 => "context_root",
        SummaryChoice = 18 => "summary_choice",
    }
);
view_code!(
    /// Whether commands can use a project's captured environment.
    EnvironmentStatus {
        Baseline = 1 => "baseline",
        Ready = 2 => "ready",
        Unavailable = 3 => "unavailable",
    }
);
view_code!(
    /// Whether a capture of a project's environment runs.
    CapturePhase { Idle = 1 => "idle", Running = 2 => "running", Failed = 3 => "failed" }
);
view_code!(
    /// Why an environment could not be inspected, captured or activated.
    EnvironmentProblem {
        InvalidRequest = 1 => "invalid_request",
        Unavailable = 2 => "unavailable",
        UnsupportedPlatform = 3 => "unsupported_platform",
        UnsupportedVersion = 4 => "unsupported_version",
        DirtySource = 5 => "dirty_source",
        UnpinnedSource = 6 => "unpinned_source",
        SourceChanged = 7 => "source_changed",
        TooLarge = 8 => "too_large",
        Evaluation = 9 => "evaluation",
        Secret = 10 => "secret",
        TimedOut = 11 => "timed_out",
        Cancelled = 12 => "cancelled",
        Interrupted = 13 => "interrupted",
        NotKept = 14 => "not_kept",
        Internal = 15 => "internal",
    }
);
view_code!(
    /// How a tool call ended; the turn continues either way.
    ToolStatus {
        Ok = 1 => "ok",
        Error = 2 => "error",
        TimedOut = 3 => "timed_out",
        Cancelled = 4 => "cancelled",
        Interrupted = 5 => "interrupted",
        NotPermitted = 6 => "not_permitted",
        Denied = 7 => "denied",
        ApprovalTimedOut = 8 => "approval_timed_out",
        WorkspaceBusy = 9 => "workspace_busy",
        ResourceBusy = 10 => "resource_busy",
        EnvironmentChanged = 11 => "environment_changed",
    }
);
view_code!(
    /// The mode policy's decision for a tool call.
    PolicyDecision {
        AutoAllowed = 1 => "auto_allowed",
        RuleAllowed = 2 => "rule_allowed",
        NeedsApproval = 3 => "needs_approval",
        NotPermitted = 4 => "not_permitted",
        Delegated = 5 => "delegated",
    }
);
view_code!(
    /// How a durable approval was resolved (event registry numbering).
    ApprovalOutcome {
        Approved = 1 => "approved",
        Denied = 2 => "denied",
        TimedOut = 3 => "timed_out",
        CancelledByStop = 4 => "cancelled_by_stop",
        Interrupted = 5 => "interrupted",
    }
);
view_code!(
    /// An approval's state as listings and the attention feed report it.
    ApprovalState {
        Pending = 1 => "pending",
        Approved = 2 => "approved",
        Denied = 3 => "denied",
        TimedOut = 4 => "timed_out",
        CancelledByStop = 5 => "cancelled_by_stop",
        Interrupted = 6 => "interrupted",
    }
);
view_code!(
    /// How the work of an accepted plan starts. Nothing chooses for the user.
    PlanStart { Continue = 1 => "continue", Fresh = 2 => "fresh" }
);
view_code!(
    /// What was decided about a plan.
    PlanOutcome { Accepted = 1 => "accepted", Rejected = 2 => "rejected" }
);
view_code!(
    /// What a token count rests on.
    TokenBasis { Reported = 1 => "reported", Adjusted = 2 => "adjusted", Estimated = 3 => "estimated" }
);
view_code!(
    /// How close the context is to being summarised.
    UsageLevel { Plenty = 1 => "plenty", Near = 2 => "near", Due = 3 => "due", Full = 4 => "full" }
);
view_code!(
    /// A process output stream.
    OutputStream { Stdout = 1 => "stdout", Stderr = 2 => "stderr" }
);
view_code!(
    /// A file's change in a diff.
    FileChange {
        Added = 1 => "added",
        Modified = 2 => "modified",
        Deleted = 3 => "deleted",
        Renamed = 4 => "renamed",
    }
);
view_code!(
    /// How a workspace action ended.
    WorkspaceOutcome {
        Succeeded = 1 => "succeeded",
        Failed = 2 => "failed",
        Stopped = 3 => "stopped",
        Interrupted = 4 => "interrupted",
    }
);

impl ApprovalState {
    /// The resolution this state names; `None` while pending or unknown.
    pub const fn outcome(self) -> Option<ApprovalOutcome> {
        match self {
            Self::Approved => Some(ApprovalOutcome::Approved),
            Self::Denied => Some(ApprovalOutcome::Denied),
            Self::TimedOut => Some(ApprovalOutcome::TimedOut),
            Self::CancelledByStop => Some(ApprovalOutcome::CancelledByStop),
            Self::Interrupted => Some(ApprovalOutcome::Interrupted),
            Self::Pending | Self::Unknown(_) => None,
        }
    }
}

impl ItemState {
    /// Whether the item runs no more.
    pub const fn is_over(self) -> bool {
        !matches!(self, Self::Queued | Self::Running | Self::Stopping)
    }
}

impl ToolEffect {
    /// The effects in a stored bitset, in code order; unknown bits are kept.
    pub(crate) fn from_bits(bits: u32) -> Vec<Self> {
        (0_u16..32)
            .filter(|bit| bits & (1_u32 << bit) != 0)
            .map(|bit| Self::from_code(bit.saturating_add(1)))
            .collect()
    }
}
