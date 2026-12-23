//! Live process output: lossy `ToolOutputDelta`s placed by stream offset.
//!
//! Deltas may repeat, overlap, arrive out of order or skip bytes. A tail keeps
//! one contiguous byte range per stream; a delta past a hole restarts it there,
//! which is also how a tail resynchronises after `DeltaGap`. The durable output
//! blob on completion is the truth (S3-2 §5.3).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use id_base::{ItemId, ToolCallId};
use protocol::ToolOutputDelta;

use super::SessionModel;
use crate::view::{
    LiveOutput, OutputSource, OutputStream, OutputTail, SessionChange, StreamState, ToolCallState,
    TranscriptEntry, WorkspaceActionState,
};

/// Most bytes kept per stream; older bytes are trimmed from the front.
const MAX_OUTPUT_TAIL: usize = 64 * 1024;

/// Live output named a call or action the chain never started.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct UnknownCall(pub(crate) ToolCallId);

/// What placing one delta did to a tail.
struct Placed {
    restarted: bool,
    offset: u64,
    fresh: Vec<u8>,
}

fn len64(len: usize) -> u64 {
    u64::try_from(len).unwrap_or(u64::MAX)
}

/// Places `data` at `offset`; `None` when it adds nothing new.
fn place(tail: &mut OutputTail, offset: u64, data: &[u8]) -> Option<Placed> {
    let end = offset.saturating_add(len64(data.len()));
    if data.is_empty() || end <= tail.end {
        return None;
    }
    let placed = if offset > tail.end {
        // Bytes before this delta were lost or never seen: restart here.
        tail.data.clear();
        tail.data.extend_from_slice(data);
        tail.start = offset;
        Placed {
            restarted: true,
            offset,
            fresh: data.to_vec(),
        }
    } else {
        // Overlap with what is kept: append only the new suffix.
        let skip = usize::try_from(tail.end.saturating_sub(offset)).ok()?;
        let fresh = data.get(skip..)?.to_vec();
        tail.data.extend_from_slice(&fresh);
        Placed {
            restarted: false,
            offset: tail.end,
            fresh,
        }
    };
    tail.end = end;
    if let Some(excess) = tail.data.len().checked_sub(MAX_OUTPUT_TAIL) {
        tail.data.drain(..excess);
        tail.start = tail.start.saturating_add(len64(excess));
    }
    Some(placed)
}

/// Applies one delta to a running output; returns the change to announce.
fn apply(
    output: &mut LiveOutput,
    source: OutputSource,
    delta: &ToolOutputDelta,
) -> Option<SessionChange> {
    let stream = OutputStream::from_code(delta.stream.get());
    let tail = match stream {
        OutputStream::Stdout => &mut output.stdout,
        OutputStream::Stderr => &mut output.stderr,
        // A stream this build does not know is skipped, never an error.
        OutputStream::Unknown(_) => return None,
    };
    let placed = place(tail, delta.offset, delta.data.as_slice())?;
    if placed.restarted {
        output.lossy = true;
    }
    output.stream = StreamState::Live;
    Some(SessionChange::Output {
        source,
        stream,
        restarted: placed.restarted,
        offset: placed.offset,
        data: placed.fresh,
    })
}

impl SessionModel {
    /// The running output of a tool call or, by the same id, a workspace action.
    /// `Ok(None)` when the call is known but not running.
    fn live_output(
        &mut self,
        call: ToolCallId,
    ) -> Result<Option<(OutputSource, &mut LiveOutput)>, UnknownCall> {
        if let Some((turn_index, entry_index)) = self.tool_index.get(&call).copied() {
            let turn = self
                .view
                .turns
                .get_mut(turn_index)
                .ok_or(UnknownCall(call))?;
            let turn_id = turn.id;
            let source = OutputSource::Tool {
                turn: turn_id,
                call,
            };
            // Only clone the shared turn when there is something to change.
            let running = matches!(
                turn.entries.get(entry_index),
                Some(TranscriptEntry::Tool(view)) if matches!(view.state, ToolCallState::Running { .. })
            );
            if !running {
                return Ok(None);
            }
            return Ok(match Arc::make_mut(turn).entries.get_mut(entry_index) {
                Some(TranscriptEntry::Tool(view)) => match &mut view.state {
                    ToolCallState::Running { output, .. } => Some((source, output)),
                    ToolCallState::Requested | ToolCallState::Completed(_) => None,
                },
                Some(TranscriptEntry::Block(_) | TranscriptEntry::User(_)) | None => None,
            });
        }
        if let Some(index) = self.child_index.get(&call).copied() {
            let turn = self.view.turns.get_mut(index).ok_or(UnknownCall(call))?;
            let source = OutputSource::Tool {
                turn: turn.id,
                call,
            };
            let child = Arc::make_mut(turn)
                .live_children
                .get_mut(&call)
                .ok_or(UnknownCall(call))?;
            return Ok(match &mut child.state {
                ToolCallState::Running { output, .. } => Some((source, output)),
                _ => None,
            });
        }
        if self.tool_ids.contains(&call) {
            return Ok(None);
        }
        // Workspace actions stream under their item id (S3-3 §6.3).
        let item = ItemId::from_bytes(call.into_bytes());
        let index = *self.action_index.get(&item).ok_or(UnknownCall(call))?;
        let Some(action) = self.view.workspace_actions.get_mut(index) else {
            return Err(UnknownCall(call));
        };
        if !matches!(action.state, WorkspaceActionState::Running(_)) {
            return Ok(None);
        }
        Ok(match &mut Arc::make_mut(action).state {
            WorkspaceActionState::Running(output) => {
                Some((OutputSource::WorkspaceAction(item), output))
            }
            WorkspaceActionState::Finished(_) => None,
        })
    }

    /// Places a lossy output delta. Late deltas after completion are dropped.
    pub(crate) fn apply_tool_output(
        &mut self,
        delta: &ToolOutputDelta,
    ) -> Result<Option<SessionChange>, UnknownCall> {
        if self.frozen() {
            return Ok(None);
        }
        Ok(self
            .live_output(delta.tool_call_id)?
            .and_then(|(source, output)| apply(output, source, delta)))
    }

    /// Output deltas were dropped: mark the tail until the next delta places.
    pub(crate) fn apply_output_gap(
        &mut self,
        call: ToolCallId,
    ) -> Result<Option<SessionChange>, UnknownCall> {
        if self.frozen() {
            return Ok(None);
        }
        Ok(self.live_output(call)?.map(|(source, output)| {
            output.lossy = true;
            output.stream = StreamState::Frozen;
            SessionChange::OutputGap { source }
        }))
    }

    /// The live stream ended: running outputs wait for a new delta or completion.
    pub(crate) fn freeze_outputs(&mut self) {
        let calls: Vec<ToolCallId> = self.running_tools.iter().copied().collect();
        for call in calls {
            if let Ok(Some((_, output))) = self.live_output(call) {
                output.stream = StreamState::Frozen;
            }
        }
        for action in &mut self.view.workspace_actions {
            if matches!(action.state, WorkspaceActionState::Running(_))
                && let WorkspaceActionState::Running(output) = &mut Arc::make_mut(action).state
            {
                output.stream = StreamState::Frozen;
            }
        }
    }
}
