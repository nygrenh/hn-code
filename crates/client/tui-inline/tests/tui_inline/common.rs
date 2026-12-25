//! Transcript builders and helpers.
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use client_state::re_exports::{
    ApprovalId, AttemptId, BlobDigest, BlockId, ItemId, MasterId, MessageId, SessionId, Timestamp,
    ToolCallId, ToolDeadline, ToolOrigin, ToolSubject, TurnId,
};
use client_state::view::{
    Actor, ApprovalCardState, ApprovalView, BlobRefView, BlockKind, BlockState, BlockView,
    ChildSummaryView, ContentView, DiffFileView, DiffSummaryView, FileChange, LiveOutput,
    MessageOrigin, Mode, OpenBlock, OutputTail, PolicyDecision, ProjectionState, Q, SessionStatus,
    SessionView, StreamState, SyncState, TitleSource, ToolCallState, ToolCallView, ToolEffect,
    ToolResultView, ToolStatus, TranscriptEntry, TurnFinish, TurnOrigin, TurnOutcome, TurnState,
    TurnView, UsageView, UserMessageView, WorkspaceActionResult, WorkspaceActionState,
    WorkspaceActionView, WorkspaceOutcome,
};
use hn_code_tui_inline::{InlineOptions, InlineTerminal, QUIET};

pub use crate::vt::Vt;

pub fn terminal(vt: &Vt) -> InlineTerminal<Vt> {
    let terminal = InlineTerminal::new(vt.clone(), InlineOptions::new()).unwrap();
    let clock = Clock::default();
    terminal.with_clock(move || {
        clock.advance(QUIET);
        clock.now()
    })
}

/// A clock that moves only when told; the one of [`terminal`] moves on with every look, so a
/// question takes keys once it was drawn.
#[derive(Clone, Debug)]
pub struct Clock(Arc<Mutex<Instant>>);

impl Default for Clock {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Instant::now())))
    }
}

impl Clock {
    pub fn now(&self) -> Instant {
        *self.0.lock().unwrap()
    }

    pub fn advance(&self, by: Duration) {
        *self.0.lock().unwrap() += by;
    }
}

// ---- transcript builders ----

pub fn master() -> MasterId {
    MasterId::from_bytes([7; 32])
}

pub fn session_id(n: u8) -> Q<SessionId> {
    Q::new(master(), SessionId::from_bytes([n; 16]))
}

fn at() -> Timestamp {
    Timestamp::from_unix_millis(1_700_000_000_000).unwrap()
}

pub fn user(n: u8, text: &str) -> TranscriptEntry {
    TranscriptEntry::User(UserMessageView {
        message_id: MessageId::from_bytes([n; 16]),
        origin: MessageOrigin::TurnStart,
        content: ContentView::Inline(text.to_owned()),
        attachments: Vec::new(),
        sent_by: Actor::Master,
        at: at(),
    })
}

fn block(n: u8, kind: BlockKind, state: BlockState) -> TranscriptEntry {
    TranscriptEntry::Block(BlockView {
        id: BlockId::from_bytes([n; 16]),
        kind,
        round: 1,
        ordinal: u32::from(n),
        state,
    })
}

pub fn open(n: u8, text: &str) -> TranscriptEntry {
    open_with_prefix(n, text, 0)
}

pub fn open_with_prefix(n: u8, text: &str, omitted: u64) -> TranscriptEntry {
    block(
        n,
        BlockKind::Text,
        BlockState::Open(OpenBlock {
            text: text.to_owned(),
            omitted_prefix_bytes: omitted,
            last_delta_seq: 0,
            stream: StreamState::Live,
        }),
    )
}

pub fn done(n: u8, text: &str) -> TranscriptEntry {
    block(
        n,
        BlockKind::Text,
        BlockState::Completed {
            content: ContentView::Inline(text.to_owned()),
            partial: false,
        },
    )
}

pub fn thinking_done(n: u8, text: &str) -> TranscriptEntry {
    block(
        n,
        BlockKind::Thinking,
        BlockState::Completed {
            content: ContentView::Inline(text.to_owned()),
            partial: false,
        },
    )
}

pub fn turn(n: u8, entries: Vec<TranscriptEntry>, outcome: Option<TurnOutcome>) -> TurnView {
    let state = match outcome {
        Some(outcome) => TurnState::Finished(TurnFinish {
            outcome,
            cut: None,
            failure_class: None,
            message: None,
            provider_detail: None,
            stop_item: None,
            effects: None,
            interrupt_reason: None,
            cleanup_incomplete: false,
            rounds: 1,
            active_ms: 0,
            wall_ms: 0,
            changes: None,
            at: at(),
        }),
        None => TurnState::Running {
            ahead: None,
            since: at(),
            phase: None,
            round: 1,
        },
    };
    TurnView {
        id: TurnId::from_bytes([n; 16]),
        item_id: ItemId::from_bytes([n; 16]),
        parent: None,
        supersedes: None,
        origin: TurnOrigin::New,
        profile: None,
        provider_kind: "test".to_owned(),
        model: "test".to_owned(),
        mode: Mode::Agent,
        submitted_by: Actor::Master,
        started_at: at(),
        state,
        usage: UsageView::default(),
        rounds: Vec::new(),
        entries,
        plan: None,
        context_root: None,
        began_with: None,
        live_children: std::collections::BTreeMap::new(),
    }
}

/// A session whose turns form one chain, each the parent of the next.
pub fn view(session: u8, mut turns: Vec<TurnView>) -> SessionView {
    let mut parent = None;
    for turn in &mut turns {
        turn.parent = turn.parent.or(parent);
        parent = Some(turn.id);
    }
    let active_path = turns.iter().map(|turn| turn.id).collect();
    let mut view = SessionView {
        session: session_id(session),
        project: None,
        title: String::new(),
        title_source: TitleSource::None,
        mode: Mode::Agent,
        default_profile: None,
        status: SessionStatus::Idle,
        archived: false,
        unavailable: false,
        head_seq: 0,
        server_head_seq: 0,
        server_pending_approvals: 0,
        oldest_approval: None,
        pending_approval_index: std::collections::BTreeMap::new(),
        sync: SyncState::Live,
        ahead: None,
        projection: ProjectionState::Current,
        active_leaf: turns.last().map(|turn| turn.id),
        active_path,
        turns: turns.into_iter().map(Arc::new).collect(),
        kept_records: Vec::new(),
        plans: Default::default(),
        summaries: Default::default(),
        choices: Default::default(),
        scratch_root: None,
        context: None,
        workspace_actions: Vec::new(),
    };
    view.index_approvals();
    view
}

pub fn approval_id(n: u8) -> ApprovalId {
    ApprovalId::from_bytes([n; 16])
}

/// A pending approval card for `run_command`.
pub fn approval(n: u8) -> ApprovalView {
    ApprovalView {
        id: approval_id(n),
        tool: "run_command".to_owned(),
        effects: vec![ToolEffect::RunProcess],
        args_preview: r#"{"argv": ["cargo", "test"]}"#.to_owned(),
        args: None,
        proposed_diff: None,
        timeout_at: None,
        args_digest: BlobDigest::from_bytes([5; 32]),
        args_size: 27,
        environment: None,
        remember_scopes: Vec::new(),
        requested_seq: u64::from(n),
        requested_at: at(),
        state: ApprovalCardState::Pending,
        answered_ahead: false,
    }
}

/// Output bytes as a live tail.
pub fn live(stdout: &str, stderr: &str) -> LiveOutput {
    let tail = |text: &str| OutputTail {
        data: text.as_bytes().to_vec(),
        start: 0,
        end: text.len() as u64,
    };
    LiveOutput {
        stdout: tail(stdout),
        stderr: tail(stderr),
        lossy: false,
        stream: StreamState::Live,
    }
}

pub fn running_tool(output: LiveOutput) -> ToolCallState {
    ToolCallState::Running {
        attempt: AttemptId::from_bytes([9; 16]),
        deadline_ms: 60_000,
        deadline_class: ToolDeadline::Native,
        started_at: at(),
        output,
    }
}

fn blob() -> BlobRefView {
    BlobRefView {
        digest: BlobDigest::from_bytes([5; 32]),
        size: 100,
        media_type: "application/json".to_owned(),
    }
}

pub fn diff() -> DiffSummaryView {
    DiffSummaryView {
        blob: blob(),
        files: vec![DiffFileView {
            path: "src/lib.rs".to_owned(),
            change: FileChange::Modified,
            insertions: 3,
            deletions: 1,
        }],
        files_total: 1,
        insertions: 3,
        deletions: 1,
    }
}

pub fn completed_tool(output: &str, exit: i32) -> ToolCallState {
    ToolCallState::Completed(Box::new(ToolResultView {
        status: if exit == 0 {
            ToolStatus::Ok
        } else {
            ToolStatus::Error
        },
        exit_code: Some(exit),
        summary: String::new(),
        output: None,
        output_preview: output.to_owned(),
        truncated: false,
        diff: Some(diff()),
        duration_ms: Some(1_500),
        partial_effects: client_state::view::Effects::None,
        at: at(),
        child_digest: None,
        capture: None,
        store_manifest: None,
    }))
}

/// A `run_command` call, with an approval card when `approval` is set.
pub fn tool(n: u8, state: ToolCallState, approval: Option<ApprovalView>) -> TranscriptEntry {
    TranscriptEntry::Tool(Box::new(ToolCallView {
        id: ToolCallId::from_bytes([n; 16]),
        round: 1,
        ordinal: u32::from(n),
        origin: ToolOrigin::Model {
            provider_call_id: "call".try_into().unwrap(),
            ordinal: u32::from(n),
        },
        subject: ToolSubject::Other("command".try_into().unwrap()),
        args_digest: BlobDigest::from_bytes([5; 32]),
        args_size: 29,
        environment: None,
        requested_seq: u64::from(n),
        child_summary: ChildSummaryView::default(),
        tool: "run_command".to_owned(),
        effects: vec![ToolEffect::RunProcess],
        args: ContentView::Inline(r#"{"argv": ["cargo",   "test"]}"#.to_owned()),
        decision: if approval.is_some() {
            PolicyDecision::NeedsApproval
        } else {
            PolicyDecision::AutoAllowed
        },
        matched_rule: None,
        requested_at: at(),
        approval,
        state,
    }))
}

/// An Execute action of item `n`; finished with `exit` when given.
pub fn action(n: u8, output: &str, exit: Option<i32>) -> Arc<WorkspaceActionView> {
    let state = match exit {
        None => WorkspaceActionState::Running(live(output, "")),
        Some(code) => WorkspaceActionState::Finished(WorkspaceActionResult {
            outcome: if code == 0 {
                WorkspaceOutcome::Succeeded
            } else {
                WorkspaceOutcome::Failed
            },
            failure_class: None,
            exit_code: Some(code),
            output: None,
            output_preview: output.to_owned(),
            duration_ms: 250,
            effects: None,
            at: at(),
        }),
    };
    Arc::new(WorkspaceActionView {
        item: ItemId::from_bytes([n; 16]),
        attempt: AttemptId::from_bytes([n; 16]),
        summary: "make lint".to_owned(),
        started_by: Actor::Master,
        started_at: at(),
        state,
    })
}

/// Lines `prefix 0` .. `prefix n-1`, each newline-terminated.
pub fn numbered(prefix: &str, n: usize) -> String {
    (0..n).map(|i| format!("{prefix} {i}\n")).collect()
}

/// How often `line` appears in `rows`.
pub fn count(rows: &[String], line: &str) -> usize {
    rows.iter().filter(|row| row.as_str() == line).count()
}
