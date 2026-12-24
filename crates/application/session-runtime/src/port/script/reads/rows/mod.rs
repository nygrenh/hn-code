//! Rows of recorded calls as a script sees them.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::{CallQuery, CallRow, CallState, CaptureState, OutputCapture, RUN_SCRIPT_NAME};
use event_records::{ArgsContent, ToolCapture};
use session::{
    CallFilter, CallHead, ToolCallRecord, ToolCallState,
    re_exports::{Effects, Timestamp, TurnId},
    subject_text,
};
use tokio::time::timeout;

use super::{super::Resources, timed_out, unreadable};

/// Most bytes of a script's first line shown as its subject.
const MAX_LINE_BYTES: usize = 100;

impl Resources {
    pub(super) async fn find(&self, query: CallQuery) -> Result<Vec<CallRow>, agent::Error> {
        let CallQuery {
            id,
            script,
            tool,
            contains,
            limit,
        } = query;
        let filter = CallFilter {
            except: id.is_none().then_some(self.parent),
            ids: id.map(agent::CallIdPrefix::range),
            turn: None,
            parent: script,
            tool,
            contains,
        };
        let heads = timeout(
            self.deadline,
            self.db.branch_calls(self.turn, filter, limit),
        )
        .await
        .map_err(|_elapsed| timed_out())?
        .map_err(unreadable)?;
        let now = Timestamp::now().map_err(unreadable)?;
        let mut rows = Vec::with_capacity(heads.len());
        for head in heads {
            let mut row = call_row(&head, self.turn, now);
            if row.tool == RUN_SCRIPT_NAME && row.subject.is_empty() {
                row.subject = self.first_line(&head).await?;
            }
            rows.push(row);
        }
        Ok(rows)
    }

    /// The first line of a script that is not a comment; empty when its stored start has none.
    async fn first_line(&self, head: &CallHead) -> Result<String, agent::Error> {
        let row = timeout(self.deadline, self.db.tool_call(head.tool_call_id))
            .await
            .map_err(|_elapsed| timed_out())?
            .map_err(unreadable)?;
        Ok(row.and_then(|row| code_line(&row)).unwrap_or_default())
    }
}

fn code_line(row: &ToolCallRecord) -> Option<String> {
    let args = match &row.args {
        ArgsContent::Inline(args) => args.as_str(),
        ArgsContent::Blob { preview, .. } => preview.as_str(),
    };
    let code = json_base::string_start(args, "code")?;
    let line = code
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))?;
    line.get(..line.floor_char_boundary(MAX_LINE_BYTES))
        .map(str::to_owned)
}

fn call_row(head: &CallHead, turn: TurnId, now: Timestamp) -> CallRow {
    let state = match (head.state, head.status) {
        (ToolCallState::Requested, _) => CallState::Requested,
        (ToolCallState::AwaitingApproval, _) => CallState::AwaitingApproval,
        (ToolCallState::Running, _) | (ToolCallState::Completed, None) => CallState::Running,
        (ToolCallState::Completed, Some(status)) => {
            CallState::Ended(turn_engine::sub_call_status(status))
        }
    };
    CallRow {
        call_id: head.tool_call_id,
        script: head.parent,
        tool: head.tool_name.as_str().to_owned(),
        subject: subject_text(&head.subject),
        state,
        started: head.started,
        exit_code: head.exit_code,
        partial_effects: head.partial_effects == Effects::Possible,
        kept_bytes: head.kept_bytes,
        age: head
            .ended_at
            .map(|ended| now.saturating_duration_since(ended)),
        changes_since: head.changes_since,
        this_turn: head.turn_id == turn,
    }
}

/// What is stored of a call's output; `None` when it recorded none.
pub(super) fn capture(row: &ToolCallRecord) -> Option<OutputCapture> {
    let Some(ToolCapture {
        state,
        retained_start,
        retained_bytes,
        total_bytes,
        ..
    }) = row.capture
    else {
        let size = row.output.as_ref()?.size;
        let mut capture = OutputCapture::complete(size);
        if row.output_truncated {
            capture.state = CaptureState::Capped;
            capture.original_bytes = None;
        }
        return Some(capture);
    };
    Some(OutputCapture {
        state: match state {
            event_records::CaptureState::Complete => CaptureState::Complete,
            event_records::CaptureState::Capped => CaptureState::Capped,
            event_records::CaptureState::Incomplete => CaptureState::Incomplete,
            event_records::CaptureState::Missing => CaptureState::Missing,
        },
        retained_start,
        captured_bytes: retained_bytes,
        original_bytes: total_bytes,
    })
}
