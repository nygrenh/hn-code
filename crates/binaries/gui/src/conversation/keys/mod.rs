//! Stable, master-qualified keys of transcript rows: widget state and
//! expansion follow a row across inserts, never its position.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{BlockId, MessageId, SessionId, ToolCallId, TurnId};
use client_state::view::{Q, TranscriptEntry, TurnView};
use id_base::{ContextRootId, PlanId, SummaryId};

/// What a row shows, by its own durable id.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum RowId {
    /// A user message.
    User(MessageId),
    /// A text or thinking block.
    Block(BlockId),
    /// A tool call, its output and its approval card.
    Tool(ToolCallId),
    /// The rest of a tool call's output or diff.
    ToolMore(ToolCallId),
    /// All lines of a script's source.
    ScriptSource(ToolCallId),
    /// A plan under the turn that proposed it.
    Plan(PlanId),
    /// All of a long plan.
    PlanWhole(PlanId),
    /// The plan a turn carries out.
    Work(TurnId),
    /// Where the model reads a summary or a plan instead of the older messages.
    Root(ContextRootId),
    /// A summary that is being written, or was not.
    Summary(SummaryId),
    /// How a turn ended.
    Ending(TurnId),
    /// The files a turn changed, collapsed to one line.
    Changes(TurnId),
    /// The note on a turn's rows this build cannot show.
    /// A turn's branch navigation and Regenerate.
    Branch(TurnId),
}

/// A transcript row key, unique across masters.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct RowKey {
    /// The session.
    pub(crate) session: Q<SessionId>,
    /// The row.
    pub(crate) row: RowId,
}

/// A turn key, unique across masters.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct TurnKey {
    /// The session.
    pub(crate) session: Q<SessionId>,
    /// The turn.
    pub(crate) turn: TurnId,
}

/// The id of an entry; `None` for kinds this build does not know.
pub(crate) fn row_id(entry: &TranscriptEntry) -> Option<RowId> {
    match entry {
        TranscriptEntry::User(m) => Some(RowId::User(m.message_id)),
        TranscriptEntry::Block(b) => Some(RowId::Block(b.id)),
        TranscriptEntry::Tool(t) => Some(RowId::Tool(t.id)),
    }
}

/// The keys of `turn`'s known entries, in commit order.
#[cfg(test)]
pub(crate) fn row_keys(session: Q<SessionId>, turn: &TurnView) -> Vec<RowKey> {
    turn.entries
        .iter()
        .filter_map(row_id)
        .map(|row| RowKey { session, row })
        .collect()
}
