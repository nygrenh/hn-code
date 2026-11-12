//! Hand-built session views for sink tests.
use crate::prelude::*;

use std::sync::Arc;

use client_runtime::re_exports::MasterId;
use client_state::re_exports::{BlockId, ItemId, MessageId, SessionId, Timestamp, TurnId};
use client_state::view::{
    Actor, BlockKind, BlockState, BlockView, ContentView, MessageOrigin, Mode, OpenBlock,
    ProjectionState, Q, SessionStatus, SessionView, StreamState, SyncState, TitleSource,
    TranscriptEntry, TurnFinish, TurnOrigin, TurnOutcome, TurnState, TurnView, UsageView,
    UserMessageView,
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
        failure_class: None,
        message: None,
        stop_item: None,
        effects: None,
        interrupt_reason: None,
        cleanup_incomplete: false,
        rounds: 1,
        active_ms: 1,
        wall_ms: 1,
        at: epoch(),
    })
}

pub(crate) fn running() -> TurnState {
    TurnState::Running {
        phase: None,
        round: 1,
    }
}

/// One turn with a user message and the given blocks.
pub(crate) fn view(blocks: &[(BlockId, BlockState)], state: TurnState) -> SessionView {
    let mut entries = vec![TranscriptEntry::User(UserMessageView {
        message_id: MessageId::from_bytes([5; 16]),
        origin: MessageOrigin::TurnStart,
        content: ContentView::Inline(String::from("what is tau?")),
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
        entries,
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
        sync: SyncState::Live,
        projection: ProjectionState::Current,
        active_leaf: Some(TURN),
        active_path: vec![TURN],
        turns: vec![Arc::new(turn)],
        kept_records: Vec::new(),
    }
}

/// The views a streaming turn passes through, ending finished.
pub(crate) fn streaming_steps() -> Vec<SessionView> {
    vec![
        view(&[], running()),
        view(&[(FIRST, open("Tau is a"))], running()),
        view(&[(FIRST, open("Tau is a coding\nagent that"))], running()),
        view(
            &[(
                FIRST,
                completed("Tau is a coding\nagent that runs turns.\n"),
            )],
            running(),
        ),
        view(
            &[
                (
                    FIRST,
                    completed("Tau is a coding\nagent that runs turns.\n"),
                ),
                (SECOND, open("More")),
            ],
            running(),
        ),
        view(
            &[
                (
                    FIRST,
                    completed("Tau is a coding\nagent that runs turns.\n"),
                ),
                (SECOND, completed("More text.")),
            ],
            running(),
        ),
        view(
            &[
                (
                    FIRST,
                    completed("Tau is a coding\nagent that runs turns.\n"),
                ),
                (SECOND, completed("More text.")),
            ],
            finished(TurnOutcome::Completed),
        ),
    ]
}
