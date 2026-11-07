//! Open view codes: known values plus a preserved `Unknown`, never a decode failure.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module only declares codes"
)]
use crate::prelude::*;

/// Declares a view code from one table; values match the wire and event registries.
macro_rules! view_code {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $value:literal => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
        #[non_exhaustive]
        pub enum $name {
            $(
                #[doc = concat!("`", $text, "`.")]
                $variant,
            )+
            /// A value this build does not know; shown as `unknown (n)`.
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

            /// The registry name, or `None` for an unknown code.
            pub const fn name(self) -> Option<&'static str> {
                match self {
                    $(Self::$variant => Some($text),)+
                    Self::Unknown(_) => None,
                }
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                match self.name() {
                    Some(name) => formatter.write_str(name),
                    None => write!(formatter, "unknown ({})", self.code()),
                }
            }
        }
    };
}

view_code!(
    /// Session policy mode.
    Mode { Ask = 1 => "ask", Plan = 2 => "plan", Agent = 3 => "agent" }
);
view_code!(
    /// Core-derived session status, shown as received.
    SessionStatus {
        Idle = 1 => "idle",
        Queued = 2 => "queued",
        Running = 3 => "running",
        AwaitingApproval = 4 => "awaiting_approval",
        Error = 5 => "error",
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
        RoundLimit = 9 => "round_limit",
        TurnBudgetExceeded = 10 => "turn_budget_exceeded",
        WorkspaceError = 11 => "workspace_error",
        WorkspaceBusy = 12 => "workspace_busy",
        ResourceBusy = 13 => "resource_busy",
        Internal = 14 => "internal",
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
    /// What a running turn is doing.
    TurnPhase {
        WaitingForModel = 1 => "waiting_for_model",
        Streaming = 2 => "streaming",
        RunningTool = 3 => "running_tool",
        AwaitingApproval = 4 => "awaiting_approval",
        WaitingForWorkspace = 5 => "waiting_for_workspace",
        WaitingForResource = 6 => "waiting_for_resource",
        Stopping = 7 => "stopping",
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
        Commit = 8 => "commit",
        Apply = 9 => "apply",
        GenerateTitle = 10 => "generate_title",
        Stop = 11 => "stop",
        SetTitle = 12 => "set_title",
    }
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
    ReasoningLevel { Low = 1 => "low", Medium = 2 => "medium", High = 3 => "high" }
);
view_code!(
    /// A tool effect class.
    ToolEffect {
        ReadWorkspace = 1 => "read_workspace",
        WriteWorkspace = 2 => "write_workspace",
        RunProcess = 3 => "run_process",
        Network = 4 => "network",
        External = 5 => "external",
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
        Worktree = 12 => "worktree",
    }
);
