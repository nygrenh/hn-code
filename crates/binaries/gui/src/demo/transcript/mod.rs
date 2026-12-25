//! The sample transcript: one finished turn and one running.
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{
    BlockId, ItemId, MessageId, ProjectId, SessionId, ToolCallId, TurnId,
};
use client_state::view::{
    Actor, BlockKind, BlockState, BlockView, CostView, MessageOrigin, Mode, OpenBlock,
    PolicyDecision, ProjectionState, Q, RoundView, SessionStatus, SessionView, StreamState,
    SyncState, TitleSource, ToolCallState, ToolEffect, ToolResultView, ToolStatus, TranscriptEntry,
    TurnFinish, TurnOrigin, TurnOutcome, TurnState, TurnView, UsageView, UserMessageView,
};

use super::{at, id, text, tools};

pub(super) fn block(n: u32, kind: BlockKind, ordinal: u32, state: BlockState) -> TranscriptEntry {
    TranscriptEntry::Block(BlockView {
        id: BlockId::from_bytes(id(5, n)),
        kind,
        round: 1,
        ordinal,
        state,
    })
}

pub(super) fn tool_row(
    n: u32,
    tool: &str,
    args: &str,
    summary: &str,
    output: &str,
) -> Result<TranscriptEntry, Error> {
    let result = ToolResultView {
        status: ToolStatus::Ok,
        exit_code: None,
        summary: summary.into(),
        output: None,
        output_preview: output.into(),
        truncated: false,
        diff: None,
        duration_ms: Some(20),
        partial_effects: client_state::view::Effects::None,
        at: at(-5)?,
        child_digest: None,
        capture: None,
        store_manifest: None,
    };
    let mut call = tools::call(
        ToolCallId::from_bytes(id(7, n)),
        tool,
        ToolEffect::ReadWorkspace,
        args,
        ToolCallState::Completed(Box::new(result)),
    )?;
    call.decision = PolicyDecision::AutoAllowed;
    call.requested_at = at(-5)?;
    Ok(TranscriptEntry::Tool(Box::new(call)))
}

pub(super) fn user(n: u32, body: &str, minutes: i64) -> Result<TranscriptEntry, Error> {
    Ok(TranscriptEntry::User(UserMessageView {
        message_id: MessageId::from_bytes(id(4, n)),
        origin: MessageOrigin::TurnStart,
        content: text(body),
        attachments: vec![],
        sent_by: Actor::Master,
        at: at(minutes)?,
    }))
}

pub(super) fn turn(
    n: u32,
    parent: Option<u32>,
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
        rounds: Vec::new(),
        entries,
        plan: None,
        context_root: None,
        began_with: None,
        live_children: std::collections::BTreeMap::new(),
    })
}

pub(super) fn transcript(session: Q<SessionId>) -> Result<SessionView, Error> {
    let done = TurnState::Finished(TurnFinish {
        outcome: TurnOutcome::Completed,
        cut: None,
        failure_class: None,
        message: None,
        provider_detail: None,
        stop_item: None,
        effects: None,
        interrupt_reason: None,
        cleanup_incomplete: false,
        rounds: 1,
        active_ms: 14_000,
        wall_ms: 15_000,
        changes: None,
        at: at(-4)?,
    });
    let complete = |s: &str| BlockState::Completed {
        content: text(s),
        partial: false,
    };
    let mut first = turn(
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
                "",
            )?,
            tool_row(
                2,
                "edit",
                r#"{"path":"crates/binaries/gui/src/dock/mod.rs","old":"let ratio = 0.5;","new":"let ratio = 0.62;"}"#,
                "edited crates/binaries/gui/src/dock/mod.rs: +1 -1 lines",
                "",
            )?,
            tool_row(
                3,
                "run_command",
                r#"{"command":"cargo nextest run -p hn-code-gui dock"}"#,
                "exit code 0",
                "Starting 12 tests\n        PASS dock::tree\nSummary 12 tests run: 12 passed",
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
    // Routed to a fallback model, billed by the provider.
    first.usage = UsageView {
        input: 12_340,
        output: 1_120,
        reasoning: 800,
        cache_read: 4_000,
        cost: Some(CostView::from_pico(4_200_000_000)),
        ..UsageView::default()
    };
    first.rounds = vec![RoundView {
        round: 1,
        usage: first.usage,
        served_model: Some("claude-fallback".into()),
        served_provider: Some("anthropic".into()),
        intent_count: 0,
        admission: None,
    }];
    let running = TurnState::Running {
        ahead: None,
        phase: None,
        round: 1,
        since: at(-1)?,
    };
    let live = BlockState::Open(OpenBlock {
        text: "Porting the palette next: the fuzzy matcher keeps its".into(),
        omitted_prefix_bytes: 0,
        last_delta_seq: 3,
        stream: StreamState::Live,
    });
    let mut entries = vec![user(2, "Port it to hn-code with tests.", -1)?];
    entries.extend(tools::live_tools()?);
    entries.push(block(3, BlockKind::Text, 2, live));
    let second = turn(2, Some(1), running, entries)?;
    let path = vec![first.id, second.id];
    let mut view = SessionView {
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
        ahead: None,
        projection: ProjectionState::Current,
        active_leaf: Some(second.id),
        active_path: path,
        turns: vec![Arc::new(first), Arc::new(second)],
        kept_records: vec![],
        plans: Default::default(),
        summaries: Default::default(),
        choices: Default::default(),
        context: None,
        scratch_root: None,
        workspace_actions: vec![],
        server_pending_approvals: 0,
        oldest_approval: None,
        pending_approval_index: std::collections::BTreeMap::new(),
    };
    view.index_approvals();
    Ok(view)
}
