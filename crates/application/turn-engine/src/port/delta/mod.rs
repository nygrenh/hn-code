//! Ephemeral updates of a running turn; each payload fits one wire delta.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::fmt;

use agent::re_exports::OutputStream;
use session::re_exports::{BlockId, SummaryId, ToolCallId};

/// Largest payload of one [`TurnDelta`], in bytes: the wire's delta bound.
pub const MAX_DELTA_BYTES: usize = 8 * 1024;

/// What the turn is doing, for `TurnProgress`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TurnPhase {
    /// A provider call was sent.
    WaitingForModel,
    /// The model started producing text, reasoning or a tool call.
    Streaming,
    /// A tool is executing.
    RunningTool,
    /// A tool call waits for its approval.
    AwaitingApproval,
    /// A tool call waits for the project folder; reported by the port.
    WaitingForWorkspace,
    /// A round waits in the queue of its model server; reported by the port.
    QueuedForModel {
        /// Requests that must end before this one starts.
        ahead: u32,
    },
    /// Other sessions use every `session-active` permit; reported by the port.
    WaitingForResource,
}

/// One ephemeral update; it bypasses the store and may be dropped.
///
/// Every payload is at most [`MAX_DELTA_BYTES`]. Text is cut at character
/// boundaries; tool output at UTF-8 boundaries where the bytes are valid UTF-8.
#[derive(Clone)]
pub enum TurnDelta {
    /// Text of an open block, in order.
    Block {
        /// The block.
        block: BlockId,
        /// The fragment.
        text: String,
    },
    /// Argument text of a call not yet requested durably.
    ToolArgs {
        /// The id its `ToolCallRequested` will carry.
        tool_call: ToolCallId,
        /// The fragment.
        json: String,
    },
    /// Live output of a running tool, as `ToolOutputDelta`.
    ToolOutput {
        /// The call.
        tool_call: ToolCallId,
        /// The pipe.
        stream: OutputStream,
        /// The byte offset of `data` within its stream.
        offset: u64,
        /// The bytes.
        data: Vec<u8>,
    },
    /// The turn's phase changed.
    Phase {
        /// The round.
        round: u32,
        /// The phase.
        phase: TurnPhase,
    },
    /// The phase of a summary the turn started.
    SummaryPhase {
        /// The run.
        summary: SummaryId,
        /// The phase.
        phase: TurnPhase,
    },
}

impl fmt::Debug for TurnDelta {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Block { block, text } => formatter
                .debug_struct("Block")
                .field("block", block)
                .field("text_bytes", &text.len())
                .finish(),
            Self::ToolArgs { tool_call, json } => formatter
                .debug_struct("ToolArgs")
                .field("tool_call", tool_call)
                .field("json_bytes", &json.len())
                .finish(),
            Self::ToolOutput {
                tool_call,
                stream,
                offset,
                data,
            } => formatter
                .debug_struct("ToolOutput")
                .field("tool_call", tool_call)
                .field("stream", stream)
                .field("offset", offset)
                .field("data_bytes", &data.len())
                .finish(),
            Self::Phase { round, phase } => formatter
                .debug_struct("Phase")
                .field("round", round)
                .field("phase", phase)
                .finish(),
            Self::SummaryPhase { summary, phase } => formatter
                .debug_struct("SummaryPhase")
                .field("summary", summary)
                .field("phase", phase)
                .finish(),
        }
    }
}
