//! Sizes of rendered messages.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::ChatMessage;
use session::{BranchTurn, re_exports::TurnId};

use crate::context::byte_count;

/// Bytes of one step: the messages before a round, its reply and its results.
pub(in crate::context) struct StepBytes {
    pub(in crate::context) turn: TurnId,
    pub(in crate::context) round: u32,
    /// All of it.
    pub(in crate::context) total: u64,
    /// The user's messages.
    pub(in crate::context) user: u64,
    /// What the scripts returned.
    pub(in crate::context) results: u64,
    /// The reply, when it goes back as the model wrote it.
    pub(in crate::context) reply: Option<ReplyBytes>,
}

/// A reply that is sent again.
#[derive(Clone, Copy)]
pub(in crate::context) struct ReplyBytes {
    pub(in crate::context) bytes: u64,
    /// Whether its reasoning goes along.
    pub(in crate::context) reasoning: bool,
}

/// Measures the messages of one step, of which the first `users` are the user's.
pub(super) fn step_bytes(
    turn: &BranchTurn,
    round: u32,
    messages: &[ChatMessage],
    users: usize,
    exact: bool,
) -> StepBytes {
    let mut step = StepBytes {
        turn: turn.turn.turn_id,
        round,
        total: 0,
        user: 0,
        results: 0,
        reply: None,
    };
    for (index, message) in messages.iter().enumerate() {
        let bytes = byte_count(message_bytes(message));
        step.total = step.total.saturating_add(bytes);
        match message {
            ChatMessage::User { .. } if index < users => {
                step.user = step.user.saturating_add(bytes);
            }
            ChatMessage::ToolResult { .. } => step.results = step.results.saturating_add(bytes),
            ChatMessage::Assistant { blocks, replay, .. } if exact => {
                let thinking = blocks
                    .iter()
                    .any(|block| block.kind == agent::BlockKind::Thinking);
                step.reply = Some(ReplyBytes {
                    bytes,
                    reasoning: thinking || replay.is_some(),
                });
            }
            ChatMessage::User { .. } | ChatMessage::Assistant { .. } => {}
        }
    }
    step
}

/// The same measure `ChatRequest::input_bytes` uses.
pub(in crate::context) fn message_bytes(message: &ChatMessage) -> usize {
    match message {
        ChatMessage::User { text } => text.len(),
        ChatMessage::Assistant {
            blocks,
            tool_calls,
            replay,
        } => {
            let blocks: usize = blocks.iter().map(|block| block.text.len()).sum();
            let replay = replay.as_ref().map_or(0, |state| state.json().len());
            let calls: usize = tool_calls
                .iter()
                .map(|call| {
                    call.id().as_str().len()
                        + call.name().as_str().len()
                        + call.arguments().as_str().len()
                })
                .sum();
            blocks + calls + replay
        }
        ChatMessage::ToolResult { call_id, content } => call_id.as_str().len() + content.len(),
    }
}
