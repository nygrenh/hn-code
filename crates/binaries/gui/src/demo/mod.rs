//! Sample content for `--demo`: client-state snapshots built in memory, never sent anywhere.
use crate::prelude::*;

use std::collections::HashMap;
use std::sync::Arc;

use client_state::re_exports::{
    BlockId, ItemId, MasterId, MessageId, ProjectId, SessionId, Timestamp, ToolCallId, TurnId,
};
use client_state::view::{
    Actor, BlockKind, BlockState, BlockView, ContentView, MasterPhase, MessageOrigin, Mode,
    OpenBlock, PolicyDecision, ProjectView, ProjectionState, Q, SessionListView, SessionRow,
    SessionStatus, SessionView, StreamState, SyncState, TitleSource, ToolCallState, ToolCallView,
    ToolEffect, ToolResultView, ToolStatus, TranscriptEntry, TurnFinish, TurnOrigin, TurnOutcome,
    TurnState, TurnView, UsageView, UserMessageView, ViewSource, WorkspaceView,
};

use crate::model::{MasterRow, Model};

mod tools;

/// Base of the sample clock: 2026-11-01T12:00:00Z.
const T0: i64 = 1_793_534_400_000;

fn id(tag: u8, n: u8) -> [u8; 16] {
    let mut bytes = [0; 16];
    bytes[0] = tag;
    bytes[15] = n;
    bytes
}

fn at(minutes: i64) -> Result<Timestamp, Error> {
    Timestamp::from_unix_millis(T0 + minutes * 60_000)
        .map_err(|error| gui_err!(LocalState, "demo timestamp is out of range", error))
}

fn text(s: &str) -> ContentView {
    ContentView::Inline(s.into())
}

/// The sample snapshots.
///
/// # Errors
/// [`ErrorKind::LocalState`] if a sample timestamp is out of range.
pub(crate) fn model() -> Result<Model, Error> {
    let master = MasterId::from_bytes([7; 32]);
    let project = |n: u8, name: &str, repo: &str| -> Result<ProjectView, Error> {
        Ok(ProjectView {
            id: Q::new(master, ProjectId::from_bytes(id(1, n))),
            name: name.into(),
            repo_path: repo.into(),
            default_branch: "main".into(),
            archived: false,
            created_by: Actor::Master,
            created_at: at(-10_000)?,
            revision: 1,
        })
    };
    let projects = vec![
        project(1, "tau", "~/code/tau")?,
        project(2, "dotfiles", "~/dotfiles")?,
    ];
    let row =
        |n: u8, p: u8, title: &str, status: SessionStatus, ago: i64| -> Result<SessionRow, Error> {
            Ok(SessionRow {
                id: Q::new(master, SessionId::from_bytes(id(2, n))),
                project: ProjectId::from_bytes(id(1, p)),
                title: title.into(),
                title_source: TitleSource::User,
                status,
                archived: false,
                unavailable: false,
                last_activity: at(-ago)?,
                head_seq: 0,
                queued: 0,
                pending_approvals: 0,
                created_by: Actor::Master,
                created_at: at(-ago - 60)?,
            })
        };
    let sessions = vec![
        row(1, 1, "Port the GUI shell", SessionStatus::Running, 1)?,
        row(2, 1, "Explain the session actor", SessionStatus::Idle, 45)?,
        row(3, 2, "Tidy fish prompt", SessionStatus::Error, 300)?,
        row(4, 1, "Bound the outbox", SessionStatus::Idle, 1_440)?,
    ];
    let first = sessions.first().map(|s| s.id);
    let mut transcripts = HashMap::new();
    if let Some(first) = first {
        transcripts.insert(first, Arc::new(transcript(first)?));
    }
    Ok(Model {
        list: SessionListView {
            projects,
            sessions,
            loaded: true,
            source: ViewSource::Master,
        },
        transcripts,
        queues: HashMap::new(),
        unsaved: std::collections::HashSet::new(),
        masters: vec![MasterRow {
            id: master,
            label: "demo".into(),
            phase: MasterPhase::Ready,
            cached: false,
            max_blob_chunk: Some(32 * 1024),
        }],
        awaiting: Vec::new(),
    })
}

fn block(n: u8, kind: BlockKind, ordinal: u32, state: BlockState) -> TranscriptEntry {
    TranscriptEntry::Block(BlockView {
        id: BlockId::from_bytes(id(5, n)),
        kind,
        round: 1,
        ordinal,
        state,
    })
}

fn tool_row(n: u8, tool: &str, args: &str, summary: &str) -> Result<TranscriptEntry, Error> {
    let result = ToolResultView {
        status: ToolStatus::Ok,
        exit_code: None,
        summary: summary.into(),
        output: None,
        output_preview: String::new(),
        truncated: false,
        diff: None,
        duration_ms: Some(20),
        partial_effects: client_state::view::Effects::None,
        at: at(-5)?,
    };
    Ok(TranscriptEntry::Tool(Box::new(ToolCallView {
        id: ToolCallId::from_bytes(id(7, n)),
        round: 1,
        ordinal: 0,
        tool: tool.into(),
        effects: vec![ToolEffect::ReadWorkspace],
        args: text(args),
        decision: PolicyDecision::AutoAllowed,
        matched_rule: None,
        requested_at: at(-5)?,
        approval: None,
        state: ToolCallState::Completed(result),
    })))
}

fn user(n: u8, body: &str, minutes: i64) -> Result<TranscriptEntry, Error> {
    Ok(TranscriptEntry::User(UserMessageView {
        message_id: MessageId::from_bytes(id(4, n)),
        origin: MessageOrigin::TurnStart,
        content: text(body),
        attachments: vec![],
        sent_by: Actor::Master,
        at: at(minutes)?,
    }))
}

fn turn(
    n: u8,
    parent: Option<u8>,
    state: TurnState,
    entries: Vec<TranscriptEntry>,
) -> Result<TurnView, Error> {
    Ok(TurnView {
        id: TurnId::from_bytes(id(3, n)),
        item_id: ItemId::from_bytes(id(6, n)),
        parent: parent.map(|p| TurnId::from_bytes(id(3, p))),
        supersedes: None,
        origin: TurnOrigin::New,
        profile: None,
        provider_kind: "anthropic".into(),
        model: "claude".into(),
        mode: Mode::Agent,
        submitted_by: Actor::Master,
        started_at: at(-5)?,
        state,
        usage: UsageView::default(),
        entries,
    })
}

fn transcript(session: Q<SessionId>) -> Result<SessionView, Error> {
    let done = TurnState::Finished(TurnFinish {
        outcome: TurnOutcome::Completed,
        failure_class: None,
        message: None,
        stop_item: None,
        effects: None,
        interrupt_reason: None,
        cleanup_incomplete: false,
        rounds: 1,
        active_ms: 14_000,
        wall_ms: 15_000,
        at: at(-4)?,
    });
    let complete = |s: &str| BlockState::Completed {
        content: text(s),
        partial: false,
    };
    let first = turn(
        1,
        None,
        done,
        vec![
            user(1, "What does the dock engine do?", -5)?,
            tool_row(
                1,
                "read_file",
                r#"{"path":"crates/binaries/gui/src/dock/mod.rs"}"#,
                "24 lines",
            )?,
            block(
                1,
                BlockKind::Thinking,
                0,
                complete("The user asks about the split tree, drag targets and springs."),
            ),
            block(
                2,
                BlockKind::Text,
                1,
                complete(
                    "It keeps every pane in a **split tree**. Dragging a title bar freezes the layout, \
             resolves drop `Target`s and springs panes into place.",
                ),
            ),
        ],
    )?;
    let running = TurnState::Running {
        phase: None,
        round: 1,
    };
    let live = BlockState::Open(OpenBlock {
        text: "Porting the palette next: the fuzzy matcher keeps its".into(),
        omitted_prefix_bytes: 0,
        last_delta_seq: 3,
        stream: StreamState::Live,
    });
    let mut entries = vec![user(2, "Port it to Tau with tests.", -1)?];
    entries.extend(tools::live_tools()?);
    entries.push(block(3, BlockKind::Text, 2, live));
    let second = turn(2, Some(1), running, entries)?;
    let path = vec![first.id, second.id];
    Ok(SessionView {
        session,
        project: Some(ProjectId::from_bytes(id(1, 1))),
        title: "Port the GUI shell".into(),
        title_source: TitleSource::User,
        mode: Mode::Agent,
        default_profile: None,
        status: SessionStatus::Running,
        archived: false,
        unavailable: false,
        head_seq: 9,
        server_head_seq: 9,
        sync: SyncState::Live,
        projection: ProjectionState::Current,
        active_leaf: Some(second.id),
        active_path: path,
        turns: vec![Arc::new(first), Arc::new(second)],
        kept_records: vec![],
        workspace: Some(WorkspaceView {
            project: ProjectId::from_bytes(id(1, 1)),
            branch: "tau/port-gui-shell".into(),
            base_revision: "4940c5f".into(),
            prepared_at: at(-5)?,
        }),
        workspace_actions: vec![],
    })
}
