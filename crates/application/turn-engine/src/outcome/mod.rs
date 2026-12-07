//! How a turn ended, as the engine reports it to the actor.
use crate::prelude::*;

use std::{fmt, time::Duration};

use session::re_exports::{
    BlockId, Effects, FailureClass, FailureMessage, FinishReason, ItemId, ToolCallId,
};

/// An open block's text when the turn ended, kept as `BlockCompleted{partial: true}`.
#[derive(Clone, Eq, PartialEq)]
pub struct PartialBlock {
    /// The block.
    pub block: BlockId,
    /// Its non-empty text so far; open blocks without text are aborted.
    pub text: String,
}

impl fmt::Debug for PartialBlock {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PartialBlock")
            .field("block", &self.block)
            .field("text_bytes", &self.text.len())
            .finish()
    }
}

/// Why a turn failed.
#[derive(Debug)]
pub struct TurnFailure {
    /// The durable class.
    pub class: FailureClass,
    /// A safe human message.
    pub message: FailureMessage,
    /// The provider's retry hint, for `provider_rate_limited`.
    pub retry_after: Option<Duration>,
    /// The provider's own error text, untrusted; quoted, never the message.
    pub detail: Option<agent::ProviderDetail>,
    /// The cause, for diagnostics; `None` when a deadline or limit ended the turn.
    pub source: Option<Error>,
}

impl TurnFailure {
    pub(crate) fn new(class: FailureClass, message: &str) -> Self {
        Self {
            class,
            message: FailureMessage::truncated(message),
            retry_after: None,
            detail: None,
            source: None,
        }
    }
}

/// How a turn ended. Never an RPC error: the actor records it durably.
#[derive(Debug)]
pub enum Outcome {
    /// The model finished.
    Completed {
        /// The last round's finish reason.
        finish: FinishReason,
    },
    /// The token fired and the engine drained.
    Stopped {
        /// Open blocks with content.
        partial: Vec<PartialBlock>,
        /// A running tool outlived `stop_drain_deadline` and its future was dropped.
        drain_timed_out: bool,
    },
    /// The turn failed.
    Failed {
        /// Why.
        failure: TurnFailure,
        /// Open blocks with content.
        partial: Vec<PartialBlock>,
    },
}

/// A tool call the engine requested but could not complete durably.
///
/// The actor's completion closes it `cancelled`, or `interrupted` on recovery.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OpenToolCall {
    /// The call.
    pub tool_call: ToolCallId,
    /// `Possible` when an effectful tool was invoked and its future was dropped.
    pub partial_effects: Effects,
}

/// What [`run_turn`](crate::run_turn) returns.
#[derive(Debug)]
pub struct TurnReport {
    /// How the turn ended.
    pub outcome: Outcome,
    /// Rounds that reached their end.
    pub rounds: u32,
    /// Turn time excluding approval waits.
    pub active: Duration,
    /// Wall time.
    pub wall: Duration,
    /// Steer items delivered at a boundary, in delivery order.
    pub delivered_steer: Vec<ItemId>,
    /// Steer items pending when no boundary was left; completion reverts them.
    pub undelivered_steer: Vec<ItemId>,
    /// The call left without a committed `ToolCallCompleted`, if any.
    pub open_tool: Option<OpenToolCall>,
}
