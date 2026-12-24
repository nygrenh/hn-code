//! Ephemeral pushes (0x08xx, S3-2 §3.8, §5.3): never stored, superseded by
//! the durable completion events.
use crate::prelude::*;

use id_base::{BlockId, SummaryId, ToolCallId, TurnId};
use serde::{Deserialize, Serialize};

use crate::types::{BlockKind, MAX_INLINE_TEXT, OutputStream, TurnPhase, WireBytes};
use crate::validate::{BoundReason, bound, text};

/// Most bytes of one delta.
pub const MAX_DELTA: usize = 8_192;
/// Most bytes of a block snapshot tail.
pub const MAX_SNAPSHOT_TEXT: usize = MAX_INLINE_TEXT;

/// The open-block tail for late joiners (0x0801).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockSnapshot {
    /// The turn.
    pub turn_id: TurnId,
    /// The block.
    pub block_id: BlockId,
    /// Block kind.
    pub block_kind: BlockKind,
    /// Last delta included; later deltas continue from here.
    pub upto_delta_seq: u32,
    /// Bytes omitted before `text`.
    pub omitted_prefix_bytes: u64,
    /// Tail text, at most 24 KiB (trimmed to the encoded budget).
    pub text: String,
}

impl Validate for BlockSnapshot {
    fn validate(&self) -> Result<(), Error> {
        text("text", &self.text, 0, MAX_SNAPSHOT_TEXT)
    }
}

/// Appended block text (0x0802).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockDelta {
    /// The block.
    pub block_id: BlockId,
    /// Contiguous per block from 1.
    pub delta_seq: u32,
    /// Text, at most 8 KiB.
    pub text: String,
}

impl Validate for BlockDelta {
    fn validate(&self) -> Result<(), Error> {
        text("text", &self.text, 0, MAX_DELTA)
    }
}

/// Appended tool-argument JSON text (0x0803).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolArgsDelta {
    /// The tool call.
    pub tool_call_id: ToolCallId,
    /// Contiguous per call from 1.
    pub delta_seq: u32,
    /// JSON text, at most 8 KiB.
    pub json_text: String,
}

impl Validate for ToolArgsDelta {
    fn validate(&self) -> Result<(), Error> {
        text("json_text", &self.json_text, 0, MAX_DELTA)
    }
}

/// Process output bytes; lossy, gaps allowed (0x0804).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolOutputDelta {
    /// The tool call.
    pub tool_call_id: ToolCallId,
    /// Stream.
    pub stream: OutputStream,
    /// Offset within the stream.
    pub offset: u64,
    /// Bytes, at most 8 KiB.
    pub data: WireBytes,
}

impl Validate for ToolOutputDelta {
    fn validate(&self) -> Result<(), Error> {
        if self.data.len() > MAX_DELTA {
            return Err(bound("data", BoundReason::TooLong));
        }
        Ok(())
    }
}

/// Latest phase of a running turn (0x0805).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnProgress {
    /// The turn.
    pub turn_id: TurnId,
    /// Phase.
    pub phase: TurnPhase,
    /// Tool round.
    pub round: u16,
    /// Requests before this one; present iff `phase` is `QUEUED_FOR_MODEL`.
    pub ahead: Option<u32>,
}

impl Validate for TurnProgress {
    fn validate(&self) -> Result<(), Error> {
        validate_ahead(self.phase, self.ahead)
    }
}

/// Latest phase of a running summary (0x0807).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SummaryProgress {
    /// The run.
    pub summary_id: SummaryId,
    /// Phase.
    pub phase: TurnPhase,
    /// Requests before this one; present iff `phase` is `QUEUED_FOR_MODEL`.
    pub ahead: Option<u32>,
}

impl Validate for SummaryProgress {
    fn validate(&self) -> Result<(), Error> {
        validate_ahead(self.phase, self.ahead)
    }
}

fn validate_ahead(phase: TurnPhase, ahead: Option<u32>) -> Result<(), Error> {
    if (phase == TurnPhase::QUEUED_FOR_MODEL) == ahead.is_some() {
        Ok(())
    } else {
        Err(bound("ahead", BoundReason::Malformed))
    }
}

/// What a `DeltaGap` refers to. Variant order is append-only.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum GapTarget {
    /// Block text deltas.
    Block(BlockId),
    /// Tool output deltas.
    ToolOutput(ToolCallId),
    /// Tool argument deltas.
    ToolArgs(ToolCallId),
}

/// Deltas were dropped; freeze the overlay (0x0806).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeltaGap {
    /// The affected stream.
    pub target: GapTarget,
}

no_bounds!(GapTarget, DeltaGap);

wire_body! {
    BlockSnapshot => BLOCK_SNAPSHOT,
    BlockDelta => BLOCK_DELTA,
    ToolArgsDelta => TOOL_ARGS_DELTA,
    ToolOutputDelta => TOOL_OUTPUT_DELTA,
    TurnProgress => TURN_PROGRESS,
    DeltaGap => DELTA_GAP,
    SummaryProgress => SUMMARY_PROGRESS,
}
