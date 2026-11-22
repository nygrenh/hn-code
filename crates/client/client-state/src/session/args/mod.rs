//! Live tool-argument text: lossy `ToolArgsDelta`s of calls not yet requested.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use id_base::ToolCallId;
use protocol::ToolArgsDelta;

use super::SessionModel;
use crate::view::SessionChange;

/// Most calls whose argument sequence is tracked at once.
const MAX_ARG_CALLS: usize = 64;

impl SessionModel {
    /// Passes on new argument text, flagging a skipped `delta_seq` as a gap.
    /// Repeats and deltas of an already requested call are dropped.
    pub(crate) fn apply_tool_args(&mut self, delta: ToolArgsDelta) -> Option<SessionChange> {
        let call = delta.tool_call_id;
        if self.frozen() || self.tool_index.contains_key(&call) {
            return None;
        }
        let last = self.args_seq.get(&call).copied();
        if last.is_some_and(|last| delta.delta_seq <= last) {
            return None;
        }
        if last.is_none() && self.args_seq.len() >= MAX_ARG_CALLS {
            self.args_seq.pop_first();
        }
        self.args_seq.insert(call, delta.delta_seq);
        Some(SessionChange::ToolArgs {
            call,
            gap: delta.delta_seq != last.unwrap_or(0).saturating_add(1),
            json: delta.json_text,
        })
    }

    /// The master dropped argument deltas of `call`.
    pub(crate) fn apply_args_gap(&self, call: ToolCallId) -> Option<SessionChange> {
        if self.frozen() || self.tool_index.contains_key(&call) {
            return None;
        }
        Some(SessionChange::ToolArgsGap { call })
    }
}
