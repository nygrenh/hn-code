//! Transcript builders and helpers.
use std::sync::Arc;

use client_state::re_exports::{
    BlockId, ItemId, MasterId, MessageId, SessionId, Timestamp, TurnId,
};
use client_state::view::{
    Actor, BlockKind, BlockState, BlockView, ContentView, MessageOrigin, Mode, OpenBlock,
    ProjectionState, Q, SessionStatus, SessionView, StreamState, SyncState, TitleSource,
    TranscriptEntry, TurnFinish, TurnOrigin, TurnOutcome, TurnState, TurnView, UsageView,
    UserMessageView,
};
use tau_tui_inline::{InlineOptions, InlineTerminal};

pub use crate::vt::Vt;

pub fn terminal(vt: &Vt) -> InlineTerminal<Vt> {
    InlineTerminal::new(vt.clone(), InlineOptions::new()).unwrap()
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
            failure_class: None,
            message: None,
            stop_item: None,
            effects: None,
            interrupt_reason: None,
            cleanup_incomplete: false,
            rounds: 1,
            active_ms: 0,
            wall_ms: 0,
            at: at(),
        }),
        None => TurnState::Running {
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
        entries,
    }
}

pub fn view(session: u8, turns: Vec<TurnView>) -> SessionView {
    let active_path = turns.iter().map(|turn| turn.id).collect();
    SessionView {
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
        sync: SyncState::Live,
        projection: ProjectionState::Current,
        active_leaf: turns.last().map(|turn| turn.id),
        active_path,
        turns: turns.into_iter().map(Arc::new).collect(),
        kept_records: Vec::new(),
    }
}

/// Lines `prefix 0` .. `prefix n-1`, each newline-terminated.
pub fn numbered(prefix: &str, n: usize) -> String {
    (0..n).map(|i| format!("{prefix} {i}\n")).collect()
}

/// How often `line` appears in `rows`.
pub fn count(rows: &[String], line: &str) -> usize {
    rows.iter().filter(|row| row.as_str() == line).count()
}
