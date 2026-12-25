//! `follow --stream` records of lossy live frames, each emitted once as it
//! arrives: tool and workspace-action output, and tool-argument text.
//!
//! Output `text` is the bytes decoded as UTF-8; invalid bytes become U+FFFD,
//! and a character split across deltas is held back until it completes.
//! `offset` is the stream byte offset of the record's first byte and `len` the
//! bytes it covers. `gap: true` means bytes before this record were lost; the
//! durable `tool_call` or `workspace_action` record carries the full output.
use crate::prelude::*;

use std::collections::HashMap;

use client_state::view::{OutputSource, OutputStream, SessionChange};
use serde_json::{Value, json};

/// Output bytes of one stream not yet emitted: the start of an unfinished
/// UTF-8 character.
#[derive(Debug, Default)]
struct Pending {
    bytes: Vec<u8>,
    offset: u64,
}

/// Live records, from session changes in arrival order.
#[derive(Debug, Default)]
pub(crate) struct LiveSink {
    pending: HashMap<(OutputSource, OutputStream), Pending>,
}

impl LiveSink {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The record of `change`, when it is a live frame.
    pub(crate) fn record(&mut self, change: &SessionChange) -> Option<Value> {
        match change {
            SessionChange::Output {
                source,
                stream,
                restarted,
                offset,
                data,
            } => self.output(*source, *stream, *restarted, *offset, data),
            SessionChange::OutputGap { source } => {
                self.pending.retain(|(pending, _), _| pending != source);
                Some(with_source(json!({ "type": "output_gap" }), *source))
            }
            SessionChange::ToolArgs { call, gap, json } => Some(json!({
                "type": "tool_args_delta",
                "tool_call": call.to_string(),
                "gap": gap,
                "text": json,
            })),
            SessionChange::ToolArgsGap { call } => Some(json!({
                "type": "tool_args_gap",
                "tool_call": call.to_string(),
            })),
            SessionChange::ToolCompleted { turn, call, .. } => {
                let source = OutputSource::Tool {
                    turn: *turn,
                    call: *call,
                };
                self.pending.retain(|(pending, _), _| *pending != source);
                None
            }
            SessionChange::ProjectionReset
            | SessionChange::Metadata
            | SessionChange::Status(..)
            | SessionChange::Sync
            | SessionChange::CaughtUp
            | SessionChange::TurnStarted(..)
            | SessionChange::TurnProgress { .. }
            | SessionChange::TurnFinished { .. }
            | SessionChange::ActiveBranch(..)
            | SessionChange::UserMessage(..)
            | SessionChange::BlockStarted { .. }
            | SessionChange::BlockDelta { .. }
            | SessionChange::BlockSnapshot { .. }
            | SessionChange::BlockFrozen { .. }
            | SessionChange::BlockCompleted { .. }
            | SessionChange::BlockAborted { .. }
            | SessionChange::ToolRequested { .. }
            | SessionChange::ToolStarted { .. }
            | SessionChange::ApprovalRequested { .. }
            | SessionChange::ApprovalResolved { .. }
            | SessionChange::PlanProposed { .. }
            | SessionChange::PlanDecided(..)
            | SessionChange::Summary(..)
            | SessionChange::ContextRoot(..)
            | SessionChange::SummaryChoice(..)
            | SessionChange::ContextUsage
            | SessionChange::WorkspaceActionStarted(..)
            | SessionChange::WorkspaceActionFinished { .. } => None,
        }
    }

    fn output(
        &mut self,
        source: OutputSource,
        stream: OutputStream,
        restarted: bool,
        offset: u64,
        data: &[u8],
    ) -> Option<Value> {
        let pending = self.pending.entry((source, stream)).or_default();
        if restarted || pending.bytes.is_empty() {
            pending.bytes.clear();
            pending.offset = offset;
        }
        pending.bytes.extend_from_slice(data);
        let ready = pending
            .bytes
            .len()
            .saturating_sub(incomplete_tail(&pending.bytes));
        let bytes: Vec<u8> = pending.bytes.drain(..ready).collect();
        let start = pending.offset;
        pending.offset = start.saturating_add(len64(bytes.len()));
        if bytes.is_empty() && !restarted {
            return None;
        }
        let record = json!({
            "type": "output",
            "stream": stream.wire_name(),
            "offset": start,
            "len": bytes.len(),
            "gap": restarted,
            "text": String::from_utf8_lossy(&bytes),
        });
        Some(with_source(record, source))
    }
}

/// Adds the fields naming `source` to `record`.
fn with_source(mut record: Value, source: OutputSource) -> Value {
    if let Some(fields) = record.as_object_mut() {
        match source {
            OutputSource::Tool { turn, call } => {
                fields.insert(String::from("turn"), json!(turn.to_string()));
                fields.insert(String::from("tool_call"), json!(call.to_string()));
            }
            OutputSource::WorkspaceAction(item) => {
                fields.insert(String::from("item"), json!(item.to_string()));
            }
        }
    }
    record
}

/// Bytes at the end of `bytes` that start a UTF-8 character still missing
/// continuation bytes.
fn incomplete_tail(bytes: &[u8]) -> usize {
    for back in 1..=bytes.len().min(3) {
        let Some(&byte) = bytes.len().checked_sub(back).and_then(|at| bytes.get(at)) else {
            return 0;
        };
        if byte & 0xc0 == 0x80 {
            continue;
        }
        let needed = match byte {
            0xf0..=0xf7 => 4,
            0xe0..=0xef => 3,
            0xc0..=0xdf => 2,
            _ => 1,
        };
        return if needed > back { back } else { 0 };
    }
    0
}

fn len64(len: usize) -> u64 {
    u64::try_from(len).unwrap_or(u64::MAX)
}
