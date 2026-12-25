//! The vocabulary of session errors.
use crate::prelude::*;

use event_records::ApprovalOutcome;
use work_queue::ItemRevision;

use crate::PlanConflict;

text_enum!(
    /// What an error is about.
    SessionEntity, "entity" {
        /// `session_meta`.
        Session = "session",
        /// `events`.
        Event = "event",
        /// `session_state` and the projections.
        Projection = "projection",
        /// `turns`.
        Turn = "turn",
        /// `context_roots`.
        ContextRoot = "context_root",
        /// `context_summaries`.
        ContextSummary = "context_summary",
        /// `summary_choices`.
        SummaryChoice = "summary_choice",
        /// `plans` and `plan_decisions`.
        Plan = "plan",
        /// `messages`.
        Message = "message",
        /// `blocks`.
        Block = "block",
        /// `tool_calls`.
        ToolCall = "tool_call",
        /// `approvals`.
        Approval = "approval",
        /// `allow_rules`.
        AllowRule = "allow_rule",
        /// `workspace` and `workspace_actions`.
        Workspace = "workspace",
        /// `work_items`.
        WorkItem = "work_item",
        /// `execution_attempts`.
        Attempt = "attempt",
        /// `idempotency`.
        Idempotency = "idempotency",
        /// `blobs` and `blob_refs`.
        Blob = "blob",
    }
);

text_enum!(
    /// A storage bound.
    SessionLimit, "limit" {
        /// More than `MAX_LIVE_RULES` live allow-rules.
        LiveRules = "live_rules",
        /// `MAX_EVENT_BYTES` or a per-field event bound.
        EventSize = "event_size",
        /// The session's blob quota.
        SessionStorage = "session_storage",
        /// The queue bound.
        Queue = "queue",
    }
);

/// What the row a conflict lost against now holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConflictCurrent {
    /// Nothing further to report.
    Unspecified,
    /// The first writer's approval outcome.
    Approval(ApprovalOutcome),
    /// The item's current revision.
    ItemRevision(ItemRevision),
    /// Why a plan cannot be answered.
    Plan(PlanConflict),
    /// The question which model writes a summary was answered or withdrawn; see
    /// [`SummaryChoiceRecord::resolution`](crate::SummaryChoiceRecord::resolution).
    ChoiceClosed,
}

text_enum!(
    /// One broken row of the validation table (S3-3 §4.4) or commit composition (§3.5).
    ValidationRule, "rule" {
        /// The record names another session.
        ForeignSession = "foreign_session",
        /// The record's sequence does not follow the head.
        SequenceGap = "sequence_gap",
        /// A session event other than `SessionCreated` came first.
        MissingGenesis = "missing_genesis",
        /// `SessionCreated` at any position but 1.
        MisplacedGenesis = "misplaced_genesis",
        /// `SessionCreated.master_id` is not this master.
        ForeignMaster = "foreign_master",
        /// A turn is already running.
        TurnAlreadyRunning = "turn_already_running",
        /// A turn id or its item was used before.
        DuplicateTurn = "duplicate_turn",
        /// `parent_turn_id` names no turn.
        UnknownParent = "unknown_parent",
        /// `parent_turn_id` names a running turn.
        RunningParent = "running_parent",
        /// `supersedes_turn_id` names no turn.
        UnknownSupersedes = "unknown_supersedes",
        /// `supersedes_turn_id` has another parent.
        SupersedesDifferentParent = "supersedes_different_parent",
        /// `TurnStarted` names another context start than its place in the tree gives.
        ContextStartMismatch = "context_start_mismatch",
        /// `TurnStarted` names another plan than the turn it replaces, a summary carries
        /// a plan no covered turn carried out, or a plan names the wrong older version.
        PlanMismatch = "plan_mismatch",
        /// A turn carries out a plan that was not accepted at its parent.
        PlanNotAccepted = "plan_not_accepted",
        /// A plan is proposed outside "Plan first".
        PlanOutsidePlanMode = "plan_outside_plan_mode",
        /// A plan id was used before.
        DuplicatePlan = "duplicate_plan",
        /// A plan without the success of the script that proposed it.
        PlanWithoutScript = "plan_without_script",
        /// The decision names no plan.
        UnknownPlan = "unknown_plan",
        /// The plan is off the branch, superseded, carried out, or already rejected.
        PlanNotOpen = "plan_not_open",
        /// An accepted plan without the queued item that carries it out.
        PlanWithoutStart = "plan_without_start",
        /// A message without text or attachments in a turn that carries out no plan.
        EmptyUserMessage = "empty_user_message",
        /// A turn starts fresh from a plan without that plan's root in its transaction.
        MissingPlanRoot = "missing_plan_root",
        /// A plan root outside the start of a turn that names it.
        MisplacedPlanRoot = "misplaced_plan_root",
        /// A context root id was used before.
        DuplicateRoot = "duplicate_root",
        /// A context root is made in a running round, or in a turn that is not the leaf.
        InvalidRootPlace = "invalid_root_place",
        /// A context root's anchor is off its branch, or not before its place.
        InvalidRootAnchor = "invalid_root_anchor",
        /// A context root names another previous root than the one in effect.
        PreviousRootMismatch = "previous_root_mismatch",
        /// A summary covers no round more than the root before it.
        RootCoversNothingNew = "root_covers_nothing_new",
        /// A kept message is not covered, out of order or repeated.
        InvalidKeptMessage = "invalid_kept_message",
        /// A summary is already being written.
        SummaryAlreadyRunning = "summary_already_running",
        /// The end of a summary names another run than the open one.
        SummaryNotRunning = "summary_not_running",
        /// A turn goes on, ends or starts while a summary is being written.
        SummaryLeft = "summary_left",
        /// A question about the writer of a summary is open already.
        ChoiceAlreadyOpen = "choice_already_open",
        /// The id of such a question was used before.
        DuplicateChoice = "duplicate_choice",
        /// A question or its answer does not fit the conversation it is about.
        ChoiceMismatch = "choice_mismatch",
        /// The end of a question names another one than the open one.
        ChoiceNotOpen = "choice_not_open",
        /// The conversation changes while a question about it is open.
        ChoiceLeft = "choice_left",
        /// An open question without the queued item of a person that waits for it.
        ChoiceWithoutItem = "choice_without_item",
        /// `ContextRootSelected` names a turn that is not the idle active leaf.
        NotIdleLeaf = "not_idle_leaf",
        /// The selected root does not exist.
        UnknownRoot = "unknown_root",
        /// The selected root belongs to another branch.
        RootOffBranch = "root_off_branch",
        /// The selected root is already in effect.
        RootAlreadySelected = "root_already_selected",
        /// A turn branched off without `ActiveBranchSet` in its transaction.
        BranchStartWithoutActiveBranchSet = "branch_start_without_active_branch_set",
        /// `ActiveBranchSet` leaf names no turn.
        UnknownLeaf = "unknown_leaf",
        /// `branch_started` outside a branch start, or naming another turn.
        UnexpectedBranchCause = "unexpected_branch_cause",
        /// A profileless turn was not failed `no_profile` in its transaction.
        NoProfileNotFailed = "no_profile_not_failed",
        /// The event names a turn that is not running.
        TurnNotRunning = "turn_not_running",
        /// `UserMessage` not right after its `TurnStarted`.
        MisplacedUserMessage = "misplaced_user_message",
        /// `before_round` is not the next round.
        InvalidSteerRound = "invalid_steer_round",
        /// `TurnFinished` while a block is open.
        OpenBlockLeft = "open_block_left",
        /// `TurnFinished` while a tool call has not completed.
        ToolCallLeft = "tool_call_left",
        /// Turn effect evidence disagrees with prior starts.
        TurnEffectsMismatch = "turn_effects_mismatch",
        /// The preceding round admission has not closed.
        RoundAdmissionLeft = "round_admission_left",
        /// A model round admission count or cutoff is inconsistent.
        InvalidRoundAdmission = "invalid_round_admission",
        /// `TurnFinished` while an approval is pending.
        PendingApprovalLeft = "pending_approval_left",
        /// `TurnFinished` while a model call is open.
        ModelCallLeft = "model_call_left",
        /// `TurnFinished.rounds` disagrees with the model calls.
        RoundsMismatch = "rounds_mismatch",
        /// `ModelCallStarted.round` is not previous + 1, or a call is open.
        InvalidRound = "invalid_round",
        /// `ModelCallStarted` names another context root than the one in effect.
        ContextRootMismatch = "context_root_mismatch",
        /// `ModelCallCompleted` matches no open call.
        NoOpenModelCall = "no_open_model_call",
        /// More than the allowed open blocks.
        TooManyOpenBlocks = "too_many_open_blocks",
        /// `BlockStarted` round or ordinal is not the next one.
        InvalidBlockOrder = "invalid_block_order",
        /// A block id was used before.
        DuplicateBlock = "duplicate_block",
        /// The block is not open.
        BlockNotOpen = "block_not_open",
        /// `ToolCallRequested` outside its round, or at a used ordinal.
        InvalidToolCallOrder = "invalid_tool_call_order",
        /// A tool call id was used before.
        DuplicateToolCall = "duplicate_tool_call",
        /// The recorded decision contradicts the policy.
        DecisionMismatch = "decision_mismatch",
        /// The tool call is not in a state this event accepts.
        InvalidToolCallState = "invalid_tool_call_state",
        /// The approval's call does not need approval, or another is pending.
        InvalidApprovalRequest = "invalid_approval_request",
        /// The approval id was used before.
        DuplicateApproval = "duplicate_approval",
        /// `ApprovalResolved` disagrees with its request.
        ApprovalMismatch = "approval_mismatch",
        /// A policy adds a rule id already used.
        DuplicateRule = "duplicate_rule",
        /// A policy removes a rule that is not live.
        RuleNotLive = "rule_not_live",
        /// `AllowRuleAdded` matches no approved remember.
        UnrememberedRule = "unremembered_rule",
        /// The action started before.
        DuplicateWorkspaceAction = "duplicate_workspace_action",
        /// `WorkspaceActionFinished` matches no started action.
        NoStartedWorkspaceAction = "no_started_workspace_action",
        /// A terminal stop target has `prior != result`.
        InvalidStopTarget = "invalid_stop_target",
        /// `StopApplied` names an item that was not stopping.
        TargetNotStopping = "target_not_stopping",
        /// `Recovered` is not the commit's first event.
        MisplacedRecovered = "misplaced_recovered",
        /// The event names an item neither queued nor changed by the commit.
        UnknownItem = "unknown_item",
        /// `WorkspaceActionStarted` for an item that is not claimed.
        ItemNotClaimed = "item_not_claimed",
        /// `SteerDelivered` without its item's delivery, or the reverse.
        SteerMismatch = "steer_mismatch",
        /// A turn or workspace end without its item's terminal state, or the reverse.
        CompletionMismatch = "completion_mismatch",
        /// The commit changes nothing.
        EmptyCommit = "empty_commit",
    }
);

pub(crate) fn violated(rule: ValidationRule) -> Error {
    session_err!(Validation { rule }, format!("event breaks rule {rule}"))
}
