//! Tool rows, approval cards and workspace-lane actions of a session.
use crate::prelude::*;

use id_base::{ApprovalId, AttemptId, ItemId, ProjectId, RuleId, ToolCallId};
use time_base::Timestamp;

use super::codes::{
    ApprovalOutcome, Effects, FailureClass, FileChange, OutputStream, PolicyDecision, ToolEffect,
    ToolStatus, WorkspaceAction, WorkspaceOutcome,
};
use super::session::{Actor, BlobRefView, ContentView, StreamState};

/// The live tail of one output stream: `data` holds stream bytes `[start, end)`.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct OutputTail {
    /// Bytes kept, at most the client's tail bound.
    pub data: Vec<u8>,
    /// Stream offset of `data[0]`; earlier bytes were trimmed or never seen.
    pub start: u64,
    /// Stream offset just past `data`.
    pub end: u64,
}

impl std::fmt::Debug for OutputTail {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OutputTail")
            .field("len", &self.data.len())
            .field("start", &self.start)
            .field("end", &self.end)
            .finish()
    }
}

/// Ephemeral process output of a running call or action; lossy, never stored.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LiveOutput {
    /// Standard output tail.
    pub stdout: OutputTail,
    /// Standard error tail.
    pub stderr: OutputTail,
    /// Whether bytes were lost; the durable output blob is complete.
    pub lossy: bool,
    /// `Frozen` after `DeltaGap` until the next delta resynchronises.
    pub stream: StreamState,
}

impl LiveOutput {
    /// The tail of one stream; `None` for a stream this build does not know.
    pub const fn tail(&self, stream: OutputStream) -> Option<&OutputTail> {
        match stream {
            OutputStream::Stdout => Some(&self.stdout),
            OutputStream::Stderr => Some(&self.stderr),
            OutputStream::Unknown(_) => None,
        }
    }
}

/// One changed file of a diff summary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiffFileView {
    /// Path, elided in the middle when long.
    pub path: String,
    /// Kind of change.
    pub change: FileChange,
    /// Inserted lines.
    pub insertions: u32,
    /// Deleted lines.
    pub deletions: u32,
}

/// Inline summary of a diff; the full diff is the blob.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiffSummaryView {
    /// The structured diff blob.
    pub blob: BlobRefView,
    /// The first files in path order.
    pub files: Vec<DiffFileView>,
    /// All changed files.
    pub files_total: u32,
    /// Inserted lines.
    pub insertions: u32,
    /// Deleted lines.
    pub deletions: u32,
}

/// How a durable tool call ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolResultView {
    /// Status; an unknown code is kept.
    pub status: ToolStatus,
    /// Process exit code.
    pub exit_code: Option<i32>,
    /// Summary the model saw.
    pub summary: String,
    /// Full output blob.
    pub output: Option<BlobRefView>,
    /// Output preview.
    pub output_preview: String,
    /// Whether the stored output was cut at its bound.
    pub truncated: bool,
    /// Diff of a workspace change.
    pub diff: Option<DiffSummaryView>,
    /// Run time in milliseconds.
    pub duration_ms: Option<u64>,
    /// Whether the call may have changed the world before it ended; `Possible`
    /// for a started call that failed or was interrupted.
    pub partial_effects: Effects,
    /// When it completed.
    pub at: Timestamp,
}

/// A tool call's progress.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ToolCallState {
    /// Proposed by the model; waiting for policy, approval or a resource.
    Requested,
    /// Running.
    Running {
        /// The execution attempt.
        attempt: AttemptId,
        /// Deadline the master set, in milliseconds.
        deadline_ms: u64,
        /// When it started.
        started_at: Timestamp,
        /// Live output.
        output: LiveOutput,
    },
    /// Durably completed; supersedes any live output.
    Completed(ToolResultView),
}

/// The resolution of an approval.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalResolution {
    /// How it was resolved.
    pub outcome: ApprovalOutcome,
    /// The responder, the stopper, or the master for timeouts and restarts.
    pub by: Actor,
    /// Deny reason.
    pub reason: Option<String>,
    /// Allow-rule added by `remember`.
    pub remember_rule: Option<RuleId>,
    /// When.
    pub at: Timestamp,
}

/// An approval card's state.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ApprovalCardState {
    /// Waiting for an answer.
    Pending,
    /// Resolved; first writer wins.
    Resolved(ApprovalResolution),
}

/// An approval card, projected from `ApprovalRequested` and `ApprovalResolved`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalView {
    /// The approval.
    pub id: ApprovalId,
    /// Tool name.
    pub tool: String,
    /// Effects the call declares.
    pub effects: Vec<ToolEffect>,
    /// Argument preview.
    pub args_preview: String,
    /// Full arguments when they did not fit inline.
    pub args: Option<BlobRefView>,
    /// When the session's approval timeout fires.
    pub timeout_at: Option<Timestamp>,
    /// When it was requested.
    pub requested_at: Timestamp,
    /// State.
    pub state: ApprovalCardState,
}

impl ApprovalView {
    /// Whether the approval still waits for an answer.
    pub const fn is_pending(&self) -> bool {
        matches!(self.state, ApprovalCardState::Pending)
    }
}

/// One tool call of a turn: requested, maybe approved, started, completed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolCallView {
    /// The call.
    pub id: ToolCallId,
    /// Model round.
    pub round: u32,
    /// Position within the round.
    pub ordinal: u32,
    /// Tool name.
    pub tool: String,
    /// Declared effects.
    pub effects: Vec<ToolEffect>,
    /// Arguments as the provider sent them: JSON text or a blob.
    pub args: ContentView,
    /// Policy decision at request time.
    pub decision: PolicyDecision,
    /// The allow-rule that matched.
    pub matched_rule: Option<RuleId>,
    /// When it was requested.
    pub requested_at: Timestamp,
    /// Its approval card, when the policy asked for one.
    pub approval: Option<ApprovalView>,
    /// Progress.
    pub state: ToolCallState,
}

/// The session worktree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceView {
    /// The project.
    pub project: ProjectId,
    /// Session branch.
    pub branch: String,
    /// Revision the branch started from.
    pub base_revision: String,
    /// When it was prepared.
    pub prepared_at: Timestamp,
}

/// How a workspace action ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceActionResult {
    /// Outcome.
    pub outcome: WorkspaceOutcome,
    /// Failure class of a failed action.
    pub failure_class: Option<FailureClass>,
    /// Process exit code.
    pub exit_code: Option<i32>,
    /// Revision before.
    pub revision_before: Option<String>,
    /// Revision after.
    pub revision_after: Option<String>,
    /// Full output blob.
    pub output: Option<BlobRefView>,
    /// Output preview.
    pub output_preview: String,
    /// Diff of the change.
    pub diff: Option<DiffSummaryView>,
    /// Run time in milliseconds.
    pub duration_ms: u64,
    /// For an interruption: whether effects may have happened.
    pub effects: Option<Effects>,
    /// When it finished.
    pub at: Timestamp,
}

/// A workspace action's progress.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum WorkspaceActionState {
    /// Running, with live output.
    Running(LiveOutput),
    /// Durably finished.
    Finished(WorkspaceActionResult),
}

/// An Execute, Commit or Apply item of the workspace lane.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceActionView {
    /// The work item.
    pub item: ItemId,
    /// Which action.
    pub action: WorkspaceAction,
    /// The execution attempt.
    pub attempt: AttemptId,
    /// What runs, for display.
    pub summary: String,
    /// The submitter.
    pub started_by: Actor,
    /// When it started.
    pub started_at: Timestamp,
    /// Progress.
    pub state: WorkspaceActionState,
}
