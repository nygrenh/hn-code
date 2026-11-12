//! Sinks for non-terminal output: final transcript rows as text, or NDJSON.
//! Both print each transcript unit once, in active-branch order.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::HashSet;

use client_state::re_exports::{BlockId, ItemId, MessageId, TurnId};
use client_state::view::{
    BlockState, ContentView, SessionView, TranscriptEntry, TurnState, TurnView,
};
use serde_json::{Value, json};
use tui_inline::{Committer, WrapWidth};

/// Marks a replay after a branch switch or projection reset in plain text.
const REPLAY_MARKER: &str = "── transcript replayed ──";

/// Final transcript rows as plain text lines, no terminal control sequences.
#[derive(Debug, Default)]
pub(crate) struct PlainSink {
    committer: Committer,
}

impl PlainSink {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Lines that became final in `view` since the last call; each row is
    /// returned exactly once unless the transcript has to be replayed.
    pub(crate) fn lines(&mut self, view: Option<&SessionView>) -> Vec<String> {
        let advance = self
            .committer
            .advance(view, WrapWidth::Unbounded, usize::MAX);
        let mut lines = Vec::new();
        if advance.clear() {
            lines.push(String::from(REPLAY_MARKER));
        }
        lines.extend(advance.history().iter().map(|row| row.text().to_owned()));
        lines
    }
}

/// A unit already emitted as NDJSON.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Emitted {
    TurnStarted(TurnId),
    Message(MessageId),
    Block(BlockId),
    TurnFinished(TurnId),
}

/// Final transcript units as NDJSON records, each exactly once.
#[derive(Debug, Default)]
pub(crate) struct JsonSink {
    emitted: HashSet<Emitted>,
}

impl JsonSink {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Records that became final in `view`. Stops at the first unit still
    /// streaming, so records keep transcript order.
    pub(crate) fn records(&mut self, view: &SessionView) -> Vec<Value> {
        let mut records = Vec::new();
        for turn in view.active_turns() {
            if self.emitted.insert(Emitted::TurnStarted(turn.id)) {
                records.push(turn_started(turn));
            }
            for entry in &turn.entries {
                match entry {
                    TranscriptEntry::User(message) => {
                        if self.emitted.insert(Emitted::Message(message.message_id)) {
                            records.push(json!({
                                "type": "user_message",
                                "turn": turn.id.to_string(),
                                "message": message.message_id.to_string(),
                                "text": content_text(&message.content),
                            }));
                        }
                    }
                    TranscriptEntry::Block(block) => {
                        if matches!(block.state, BlockState::Open(_)) {
                            return records;
                        }
                        if self.emitted.insert(Emitted::Block(block.id)) {
                            records.push(block_record(turn.id, block));
                        }
                    }
                    _ => {}
                }
            }
            let TurnState::Finished(finish) = &turn.state else {
                return records;
            };
            if self.emitted.insert(Emitted::TurnFinished(turn.id)) {
                records.push(json!({
                    "type": "turn_finished",
                    "turn": turn.id.to_string(),
                    "outcome": finish.outcome.to_string(),
                    "failure_class": finish.failure_class.map(|class| class.to_string()),
                    "message": finish.message,
                    "rounds": finish.rounds,
                    "input_tokens": turn.usage.input,
                    "output_tokens": turn.usage.output,
                }));
            }
        }
        records
    }
}

fn turn_started(turn: &TurnView) -> Value {
    json!({
        "type": "turn_started",
        "turn": turn.id.to_string(),
        "item": turn.item_id.to_string(),
        "provider_kind": turn.provider_kind,
        "model": turn.model,
        "mode": turn.mode.to_string(),
    })
}

fn block_record(turn: TurnId, block: &client_state::view::BlockView) -> Value {
    match &block.state {
        BlockState::Completed { content, partial } => json!({
            "type": "block",
            "turn": turn.to_string(),
            "block": block.id.to_string(),
            "kind": block.kind.to_string(),
            "text": content_text(content),
            "partial": partial,
        }),
        BlockState::Aborted { reason } => json!({
            "type": "block_aborted",
            "turn": turn.to_string(),
            "block": block.id.to_string(),
            "kind": block.kind.to_string(),
            "reason": reason.to_string(),
        }),
        _ => json!({
            "type": "block_ended",
            "turn": turn.to_string(),
            "block": block.id.to_string(),
        }),
    }
}

fn content_text(content: &ContentView) -> String {
    match content {
        ContentView::Inline(text) => text.clone(),
        ContentView::Blob { preview, .. } => preview.clone(),
    }
}

/// `view` reduced to the turns that ran `item`, for `send --wait`.
pub(crate) fn only_item(view: &SessionView, item: ItemId) -> SessionView {
    let mut view = view.clone();
    let turns: HashSet<TurnId> = view
        .turns
        .iter()
        .filter(|turn| turn.item_id == item)
        .map(|turn| turn.id)
        .collect();
    view.active_path.retain(|turn| turns.contains(turn));
    view
}

/// How the turn that ran `item` ended, once it has.
pub(crate) fn item_outcome(
    view: &SessionView,
    item: ItemId,
) -> Option<&client_state::view::TurnFinish> {
    view.turns
        .iter()
        .filter(|turn| turn.item_id == item)
        .find_map(|turn| match &turn.state {
            TurnState::Finished(finish) => Some(finish),
            _ => None,
        })
}
