//! Transcript texts parsed ahead of the view, reused while their turn is unchanged.
use crate::prelude::*;

use std::collections::HashMap;
use std::sync::Arc;

use client_state::re_exports::{BlockId, MessageId, ToolCallId, TurnId};
use client_state::view::{
    BlockKind, BlockState, ContentView, SessionView, ToolCallState, ToolResultView, ToolStatus,
    TranscriptEntry, TurnView,
};

use crate::ui::{Doc, parse_markdown};

pub(crate) use estimate::Estimate;

mod estimate;

/// Which markdown text of a turn.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum TextKey {
    Message(MessageId),
    Block(BlockId),
}

/// One parsed text.
#[derive(Debug)]
pub(crate) struct PreparedText {
    pub(crate) doc: Doc,
    /// What Copy puts on the clipboard; only messages offer it.
    pub(crate) copy: Option<Arc<str>>,
}

/// What one turn shows, derived from exactly the turn it holds.
#[derive(Debug)]
pub(crate) struct PreparedTurn {
    /// Held so its address cannot be reused while it identifies this entry.
    source: Arc<TurnView>,
    texts: HashMap<TextKey, PreparedText>,
    /// What opens under each finished tool call.
    outputs: HashMap<ToolCallId, Arc<str>>,
    estimate: Estimate,
}

impl PreparedTurn {
    fn new(turn: &Arc<TurnView>) -> Self {
        let mut texts = HashMap::new();
        let mut outputs = HashMap::new();
        for entry in &turn.entries {
            match entry {
                TranscriptEntry::User(message) => {
                    let (body, _) = content_text(&message.content);
                    let text = PreparedText {
                        doc: parse_markdown(body),
                        copy: Some(body.into()),
                    };
                    texts.insert(TextKey::Message(message.message_id), text);
                }
                TranscriptEntry::Block(block) if block.kind != BlockKind::Thinking => {
                    let body = match &block.state {
                        BlockState::Open(open) => &open.text,
                        BlockState::Completed { content, .. } => content_text(content).0,
                        BlockState::Aborted { .. } => continue,
                    };
                    let text = PreparedText {
                        doc: parse_markdown(body),
                        copy: None,
                    };
                    texts.insert(TextKey::Block(block.id), text);
                }
                TranscriptEntry::Block(_) => {}
                TranscriptEntry::Tool(call) => {
                    if let ToolCallState::Completed(result) = &call.state {
                        outputs.insert(call.id, tool_output(result).into());
                    }
                }
            }
        }
        Self {
            source: Arc::clone(turn),
            texts,
            outputs,
            estimate: Estimate::of(turn),
        }
    }

    pub(crate) const fn estimate(&self) -> Estimate {
        self.estimate
    }

    pub(crate) fn text(&self, key: TextKey) -> Option<&PreparedText> {
        self.texts.get(&key)
    }

    pub(crate) fn output(&self, call: ToolCallId) -> Option<&Arc<str>> {
        self.outputs.get(&call)
    }
}

/// The prepared turns of one session.
#[derive(Debug, Default)]
pub(crate) struct PreparedSession {
    turns: HashMap<TurnId, Arc<PreparedTurn>>,
}

impl PreparedSession {
    /// Prepares `view`, keeping every turn of `previous` that is still the same value.
    pub(crate) fn new(view: &SessionView, previous: Option<&Self>) -> Self {
        let turns = view
            .turns
            .iter()
            .map(|turn| {
                let kept = previous
                    .and_then(|previous| previous.turns.get(&turn.id))
                    .filter(|prepared| Arc::ptr_eq(&prepared.source, turn));
                let prepared = kept.map_or_else(|| Arc::new(PreparedTurn::new(turn)), Arc::clone);
                (turn.id, prepared)
            })
            .collect();
        Self { turns }
    }

    /// The preparation of exactly `turn`; `None` if it changed or was never prepared.
    pub(crate) fn turn(&self, turn: &TurnView) -> Option<&PreparedTurn> {
        self.turns
            .get(&turn.id)
            .filter(|prepared| std::ptr::eq(Arc::as_ptr(&prepared.source), turn))
            .map(Arc::as_ref)
    }
}

/// The text to show for `content`, and whether it is only a preview.
pub(crate) fn content_text(content: &ContentView) -> (&str, bool) {
    match content {
        ContentView::Inline(text) => (text, false),
        ContentView::Blob { preview, .. } => (preview, true),
    }
}

/// The output of a finished call, or why it failed when it printed nothing.
pub(crate) fn tool_output(result: &ToolResultView) -> &str {
    if result.output_preview.is_empty() && result.status != ToolStatus::Ok {
        &result.summary
    } else {
        &result.output_preview
    }
}
