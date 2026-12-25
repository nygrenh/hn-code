//! Hand-built session views for sink tests.
use crate::prelude::*;

use std::sync::Arc;

use client_runtime::re_exports::MasterId;
use client_state::re_exports::{
    ApprovalId, BlobDigest, BlockId, ItemId, MessageId, SessionId, Timestamp, ToolCallId,
    ToolOrigin, ToolSubject, TurnId,
};
use client_state::view::{
    Actor, AllowRule, ApprovalCardState, ApprovalView, BlockKind, BlockState, BlockView,
    ChildSummaryView, ContentView, MessageOrigin, Mode, OpenBlock, PolicyDecision, ProjectionState,
    Q, RuleMatcher, SessionStatus, SessionView, StreamState, SyncState, TitleSource, ToolCallState,
    ToolCallView, ToolEffect, ToolResultView, ToolStatus, TranscriptEntry, TurnFinish, TurnOrigin,
    TurnOutcome, TurnState, TurnView, UsageView, UserMessageView,
};

pub(crate) const TURN: TurnId = TurnId::from_bytes([1; 16]);
pub(crate) const ITEM: ItemId = ItemId::from_bytes([2; 16]);
pub(crate) const FIRST: BlockId = BlockId::from_bytes([3; 16]);
pub(crate) const SECOND: BlockId = BlockId::from_bytes([4; 16]);

fn epoch() -> Timestamp {
    Timestamp::from_unix_millis(0).unwrap()
}

pub(crate) fn open(text: &str) -> BlockState {
    BlockState::Open(OpenBlock {
        text: text.to_owned(),
        omitted_prefix_bytes: 0,
        last_delta_seq: 1,
        stream: StreamState::Live,
    })
}

pub(crate) fn completed(text: &str) -> BlockState {
    BlockState::Completed {
        content: ContentView::Inline(text.to_owned()),
        partial: false,
    }
}

pub(crate) fn finished(outcome: TurnOutcome) -> TurnState {
    TurnState::Finished(TurnFinish {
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
        active_ms: 1,
        wall_ms: 1,
        changes: None,
        at: epoch(),
    })
}

pub(crate) fn running() -> TurnState {
    TurnState::Running {
        ahead: None,
        since: epoch(),
        phase: None,
        round: 1,
    }
}

/// One turn with a user message and the given blocks.
pub(crate) fn view(blocks: &[(BlockId, BlockState)], state: TurnState) -> SessionView {
    let mut entries = vec![TranscriptEntry::User(UserMessageView {
        message_id: MessageId::from_bytes([5; 16]),
        origin: MessageOrigin::TurnStart,
        content: ContentView::Inline(String::from("what is hn-code?")),
        attachments: Vec::new(),
        sent_by: Actor::Master,
        at: epoch(),
    })];
    for (ordinal, (id, block_state)) in blocks.iter().enumerate() {
        entries.push(TranscriptEntry::Block(BlockView {
            id: *id,
            kind: BlockKind::Text,
            round: 1,
            ordinal: u32::try_from(ordinal).unwrap(),
            state: block_state.clone(),
        }));
    }
    let turn = TurnView {
        id: TURN,
        item_id: ITEM,
        parent: None,
        supersedes: None,
        origin: TurnOrigin::New,
        profile: None,
        provider_kind: String::from("openai"),
        model: String::from("gpt"),
        mode: Mode::Agent,
        submitted_by: Actor::Master,
        started_at: epoch(),
        state,
        usage: UsageView::default(),
        rounds: Vec::new(),
        entries,
        plan: None,
        context_root: None,
        began_with: None,
        live_children: std::collections::BTreeMap::new(),
    };
    SessionView {
        session: Q::new(
            MasterId::from_bytes([9; 32]),
            SessionId::from_bytes([8; 16]),
        ),
        project: None,
        title: String::new(),
        title_source: TitleSource::None,
        mode: Mode::Agent,
        default_profile: None,
        status: SessionStatus::Running,
        archived: false,
        unavailable: false,
        head_seq: 5,
        server_head_seq: 5,
        server_pending_approvals: 0,
        oldest_approval: None,
        pending_approval_index: std::collections::BTreeMap::new(),
        sync: SyncState::Live,
        ahead: None,
        projection: ProjectionState::Current,
        active_leaf: Some(TURN),
        active_path: vec![TURN],
        turns: vec![Arc::new(turn)],
        kept_records: Vec::new(),
        plans: Default::default(),
        summaries: Default::default(),
        choices: Default::default(),
        context: None,
        scratch_root: None,
        workspace_actions: Vec::new(),
    }
}

pub(crate) const CALL: ToolCallId = ToolCallId::from_bytes([6; 16]);
pub(crate) const APPROVAL: ApprovalId = ApprovalId::from_bytes([7; 16]);
/// Arguments of the scripted tool call.
pub(crate) const ARGS: &str = r#"{"command": "cargo test"}"#;

/// A `run_command` call that waits for approval, or completed with `ok`.
pub(crate) fn tool_call(completed: bool) -> ToolCallView {
    let state = if completed {
        ToolCallState::Completed(Box::new(ToolResultView {
            status: ToolStatus::Ok,
            exit_code: Some(0),
            summary: String::from("tests passed"),
            output: None,
            output_preview: String::from("test result: ok. 3 passed"),
            truncated: false,
            diff: None,
            duration_ms: Some(1_200),
            partial_effects: client_state::view::Effects::None,
            at: epoch(),
            child_digest: None,
            capture: None,
            store_manifest: None,
        }))
    } else {
        ToolCallState::Requested
    };
    ToolCallView {
        id: CALL,
        round: 1,
        ordinal: 1,
        origin: ToolOrigin::Model {
            provider_call_id: "call".try_into().unwrap(),
            ordinal: 1,
        },
        subject: ToolSubject::Other("command".try_into().unwrap()),
        args_digest: BlobDigest::from_bytes([5; 32]),
        args_size: 25,
        environment: None,
        requested_seq: 4,
        child_summary: ChildSummaryView::default(),
        tool: String::from("run_command"),
        effects: vec![ToolEffect::RunProcess],
        args: ContentView::Inline(String::from(ARGS)),
        decision: PolicyDecision::NeedsApproval,
        matched_rule: None,
        requested_at: epoch(),
        approval: Some(ApprovalView {
            id: APPROVAL,
            tool: String::from("run_command"),
            effects: vec![ToolEffect::RunProcess],
            args_preview: String::from(ARGS),
            args: None,
            proposed_diff: None,
            timeout_at: None,
            args_digest: BlobDigest::from_bytes([5; 32]),
            args_size: 25,
            environment: None,
            remember_scopes: vec![AllowRule {
                tool: String::from("run_command"),
                effect: ToolEffect::RunProcess,
                matcher: RuleMatcher::ArgvPrefix(vec![String::from("cargo")]),
                environment: None,
            }],
            requested_seq: 4,
            requested_at: epoch(),
            state: ApprovalCardState::Pending,
            answered_ahead: false,
        }),
        state,
    }
}

/// `view` with `call` appended to its turn.
pub(crate) fn with_tool(mut view: SessionView, call: ToolCallView) -> SessionView {
    let mut turn = view.turns[0].as_ref().clone();
    turn.entries.push(TranscriptEntry::Tool(Box::new(call)));
    view.turns[0] = Arc::new(turn);
    view.index_approvals();
    view
}

/// The views a streaming turn passes through, ending finished.
pub(crate) fn streaming_steps() -> Vec<SessionView> {
    vec![
        view(&[], running()),
        view(&[(FIRST, open("hn-code is a"))], running()),
        view(
            &[(FIRST, open("hn-code is a coding\nagent that"))],
            running(),
        ),
        view(
            &[(
                FIRST,
                completed("hn-code is a coding\nagent that runs turns.\n"),
            )],
            running(),
        ),
        view(
            &[
                (
                    FIRST,
                    completed("hn-code is a coding\nagent that runs turns.\n"),
                ),
                (SECOND, open("More")),
            ],
            running(),
        ),
        view(
            &[
                (
                    FIRST,
                    completed("hn-code is a coding\nagent that runs turns.\n"),
                ),
                (SECOND, completed("More text.")),
            ],
            running(),
        ),
        view(
            &[
                (
                    FIRST,
                    completed("hn-code is a coding\nagent that runs turns.\n"),
                ),
                (SECOND, completed("More text.")),
            ],
            finished(TurnOutcome::Completed),
        ),
    ]
}
