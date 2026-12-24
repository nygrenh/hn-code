//! Tool rows, approval cards and workspace-lane actions of a session.
use crate::prelude::*;

use id_base::{ApprovalId, AttemptId, ItemId, ProjectId, RuleId, ToolCallId};
use time_base::Timestamp;

use super::codes::{
    ApprovalOutcome, Effects, FailureClass, FileChange, OutputStream, PolicyDecision, ToolEffect,
    ToolStatus, WorkspaceOutcome,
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
    pub child_digest: Option<event_records::ChildDigest>,
    pub capture: Option<event_records::ToolCapture>,
    pub store_manifest: Option<BlobRefView>,
}

/// A tool call's progress.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ToolCallState {
    /// Proposed by the model; waiting for policy, approval or a resource.
    Requested,
    /// Running.
    Running {
        /// The execution attempt.
        attempt: AttemptId,
        /// Deadline the master set, in milliseconds.
        deadline_ms: u64,
        deadline_class: event_records::ToolDeadline,
        /// When it started.
        started_at: Timestamp,
        /// Live output.
        output: LiveOutput,
    },
    /// Durably completed; supersedes any live output.
    Completed(Box<ToolResultView>),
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
    /// What the call would change, when that is known and not too large.
    pub proposed_diff: Option<DiffSummaryView>,
    /// When the session's approval timeout fires.
    pub timeout_at: Option<Timestamp>,
    pub args_digest: event_records::re_exports::BlobDigest,
    pub args_size: u64,
    /// The captured command environment the call was checked with; `None` for the baseline.
    pub environment: Option<integrity_base::EnvironmentIdentity>,
    pub remember_scopes: Vec<super::intent::AllowRule>,
    pub requested_seq: u64,
    /// When it was requested.
    pub requested_at: Timestamp,
    /// State.
    pub state: ApprovalCardState,
    /// The master reported an answer that replay has not reached yet.
    pub answered_ahead: bool,
}

impl ApprovalView {
    /// Whether the approval still waits for an answer.
    pub const fn is_pending(&self) -> bool {
        matches!(self.state, ApprovalCardState::Pending) && !self.answered_ahead
    }
}

/// Incremental summary of a delegated parent's children.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ChildSummaryView {
    pub admitted: u32,
    pub completed: u32,
    pub pending: u32,
    pub latest: Option<ToolCallId>,
    pub latest_tool: Option<String>,
    /// The start of what the latest child acts on.
    pub latest_subject: Option<String>,
    pub latest_status: Option<ToolStatus>,
    pub started: u32,
    pub statuses: [u32; 10],
    pub groups: [event_records::ChildGroupCounts; 6],
}

impl ChildSummaryView {
    /// Children not yet completed.
    pub const fn open(&self) -> u32 {
        self.admitted.saturating_sub(self.completed)
    }

    /// Completed children that did not succeed.
    pub const fn unsuccessful(&self) -> u32 {
        let [ok, ..] = self.statuses;
        self.completed.saturating_sub(ok)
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
    pub origin: event_records::ToolOrigin,
    pub subject: event_records::ToolSubject,
    pub args_digest: event_records::re_exports::BlobDigest,
    pub args_size: u64,
    /// The captured command environment the call was checked with; `None` for the baseline.
    pub environment: Option<integrity_base::EnvironmentIdentity>,
    pub requested_seq: u64,
    pub child_summary: ChildSummaryView,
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

impl ToolCallView {
    /// A string argument of an inline call; `None` for a blob, a missing field or another type.
    pub fn arg_str(&self, name: &str) -> Option<String> {
        let ContentView::Inline(text) = &self.args else {
            return None;
        };
        json_str_field(text, name)
    }
}

/// The string field `name` of the JSON object `text`; `None` when it is missing, not a string or `text` is not valid JSON.
pub fn json_str_field(text: &str, name: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()?
        .get(name)?
        .as_str()
        .map(str::to_owned)
}

/// The start of the string field `name` that opens the JSON object `text`, which may be cut.
pub fn json_str_start(text: &str, name: &str) -> Option<String> {
    json_base::string_start(text, name)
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
    /// Full output blob.
    pub output: Option<BlobRefView>,
    /// Output preview.
    pub output_preview: String,
    /// Run time in milliseconds.
    pub duration_ms: u64,
    /// For an interruption: whether effects may have happened.
    pub effects: Option<Effects>,
    /// When it finished.
    pub at: Timestamp,
}

/// A workspace action's progress.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkspaceActionState {
    /// Running, with live output.
    Running(LiveOutput),
    /// Durably finished.
    Finished(WorkspaceActionResult),
}

/// An Execute item of the workspace lane.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceActionView {
    /// The work item.
    pub item: ItemId,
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
