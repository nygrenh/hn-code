//! The code registries of S3-3 §4.3. Append-only; value 0 is reserved.
use crate::prelude::*;

open_code!(
    /// Session mode.
    Mode { Ask = 1, Plan = 2, Agent = 3 }
);
open_code!(
    /// What holds automatic context summaries off on a branch.
    AutoHold { None = 1, UntilFull = 2 }
);
open_code!(
    /// What started a summary: a full context, a request refused for its size, or a user.
    SummaryCause { Automatic = 1, Overflow = 2, Command = 3 }
);
open_code!(
    /// How much of the conversation the writer of a summary was given.
    SummaryMethod { Whole = 1, ToAnchor = 2, Transcript = 3 }
);
open_code!(
    /// How the master knew that a conversation does not fit a model.
    ChoiceEvidence { Estimated = 1, Refused = 2 }
);
open_code!(
    /// Why a question about the writer of a summary ended without an answer.
    WithdrawnReason { MessageGone = 1, ModelChanged = 2, ConversationChanged = 3, FitsNow = 4 }
);
open_code!(
    /// What a user answered to a plan.
    PlanDecision { Accepted = 1, Rejected = 2 }
);
open_code!(
    /// What the turn that carries out a plan reads: the whole branch, or only the plan.
    PlanStart { Continue = 1, Fresh = 2 }
);
open_code!(
    /// Who set a session title.
    TitleSource { Auto = 1, User = 2 }
);
open_code!(
    /// Why a turn was started.
    TurnOrigin { New = 1, Regenerate = 2, Edit = 3, Retry = 4 }
);
open_code!(
    /// How a turn ended.
    TurnOutcome { Completed = 1, Stopped = 2, Failed = 3, Interrupted = 4, CutOff = 5 }
);
open_code!(
    /// Failure classification (S3-1 §6).
    FailureClass {
        ProviderAuth = 1,
        ProviderRateLimited = 2,
        ProviderUnavailable = 3,
        ProviderTimeout = 4,
        ProviderInvalidResponse = 5,
        ProviderInvalidRequest = 6,
        ContextTooLarge = 7,
        NoProfile = 8,
        TurnBudgetExceeded = 10,
        WorkspaceError = 11,
        WorkspaceBusy = 12,
        ResourceBusy = 13,
        Internal = 14,
        Rejected = 15,
        ProviderBilling = 16,
        ProviderModelUnavailable = 17,
        OutputLimit = 18,
        ContentFilter = 19,
        SummaryFailed = 20,
    }
);
open_code!(
    /// Whether an interrupted operation may have had side effects.
    Effects { None = 1, Possible = 2 }
);
open_code!(
    /// Why a turn was interrupted.
    InterruptReason { Crash = 1, Shutdown = 2 }
);
open_code!(
    /// Kind of a streamed content block.
    BlockKind { Text = 1, Thinking = 2 }
);
open_code!(
    /// Why a block was aborted.
    BlockAbortReason { Interrupted = 1, ProviderError = 2, StoppedEmpty = 3 }
);
open_code!(
    /// Outcome of one model call.
    ModelCallStatus { Ok = 1, Error = 2, TimedOut = 3, Cancelled = 4, Interrupted = 5 }
);
open_code!(
    /// Provider finish reason.
    FinishReason { EndTurn = 1, ToolUse = 2, MaxTokens = 3, ContentFilter = 4, Other = 5 }
);
open_code!(
    /// A tool side effect; its bit in an `EffectSet` is `1 << (code - 1)`.
    Effect {
        ReadWorkspace = 1,
        WriteWorkspace = 2,
        RunProcess = 3,
        Network = 4,
        External = 5,
        Delegates = 6,
    }
);
open_code!(
    /// Policy decision for a tool call.
    PolicyDecision { AutoAllowed = 1, RuleAllowed = 2, NeedsApproval = 3, NotPermitted = 4, Delegated = 5 }
);
open_code!(
    /// Outcome of a tool call.
    ToolStatus {
        Ok = 1,
        Error = 2,
        TimedOut = 3,
        Cancelled = 4,
        Interrupted = 5,
        NotPermitted = 6,
        Denied = 7,
        ApprovalTimedOut = 8,
        WorkspaceBusy = 9,
        ResourceBusy = 10,
        EnvironmentChanged = 11,
    }
);
open_code!(
    /// Resolution of an approval request.
    ApprovalOutcome {
        Approved = 1,
        Denied = 2,
        TimedOut = 3,
        CancelledByStop = 4,
        Interrupted = 5,
    }
);
open_code!(
    /// How an allow-rule pattern matches.
    Matcher { Any = 1, ArgvPrefix = 2, PathGlob = 3 }
);
open_code!(
    /// File change in a diff.
    FileChange { Added = 1, Modified = 2, Deleted = 3, Renamed = 4 }
);
open_code!(
    /// Outcome of a workspace action.
    WorkspaceOutcome { Succeeded = 1, Failed = 2, Stopped = 3, Interrupted = 4 }
);
open_code!(
    /// What a stop request targets.
    StopScope { RunningTurn = 1, Item = 2, Everything = 3 }
);
open_code!(
    /// Work item state.
    ItemState {
        Queued = 1,
        Running = 2,
        Stopping = 3,
        Succeeded = 4,
        Failed = 5,
        Stopped = 6,
        Interrupted = 7,
        Cancelled = 8,
        Delivered = 9,
    }
);
open_code!(
    /// Result of applying a stop to one item.
    StopResult { Stopped = 1, CompletedFirst = 2, FailedFirst = 3, DrainTimeout = 4 }
);
open_code!(
    /// Why the active branch changed.
    BranchCause { Explicit = 1, BranchStarted = 2 }
);
open_code!(
    /// Why a recovery transaction ran.
    RecoveryReason { Crash = 1, UncleanShutdown = 2 }
);
