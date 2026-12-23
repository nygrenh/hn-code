//! Keyset pages of durable script and child rows.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use event_log::ChainHead;
use event_records::EventSeq;
use id_base::{SessionId, ToolCallId, TurnId};
use work_queue::{Effects, FailureClass};

use crate::{ToolCallRecord, TurnState};

/// Continuation of a parent's ordinal-ordered child list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChildCursor {
    pub session_id: SessionId,
    pub parent: ToolCallId,
    /// Exclusive upper ordinal bound fixed on the initial page.
    pub high_water: u32,
    pub next_ordinal: u32,
}

/// Continuation of a turn's model-origin delegated calls.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptCursor {
    pub session_id: SessionId,
    pub turn: TurnId,
    /// Inclusive requested sequence bound fixed on the initial page.
    pub high_water: EventSeq,
    pub after: Option<EventSeq>,
}

/// A bounded page of child rows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChildPage {
    pub head: ChainHead,
    pub total: u32,
    pub rows: Vec<ToolCallRecord>,
    pub next: Option<ChildCursor>,
}

/// The open children of a parent at one verified head.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenChildren {
    pub head: ChainHead,
    /// Every child without a completion at `head`, listed or not.
    pub total: u32,
    /// The first of them by ordinal, as many as fit the byte limit.
    pub rows: Vec<ToolCallRecord>,
}

/// How a turn's parent stands, for the note a new turn starts with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ParentTurn {
    pub turn: TurnId,
    pub state: TurnState,
    pub failure_class: Option<FailureClass>,
    /// `None` while running and after a completed turn.
    pub effects: Option<Effects>,
    /// Tool calls the model generated that were never admitted.
    pub omitted_calls: u32,
}

/// A bounded page of model-origin script rows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScriptPage {
    pub head: ChainHead,
    pub total: u32,
    pub rows: Vec<ToolCallRecord>,
    pub next: Option<ScriptCursor>,
}
