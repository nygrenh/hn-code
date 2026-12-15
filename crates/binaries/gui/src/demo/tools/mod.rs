//! Sample tool rows: live output and a pending approval.
use crate::prelude::*;

use client_state::re_exports::{ApprovalId, AttemptId, ToolCallId};
use client_state::view::{
    ApprovalCardState, ApprovalView, LiveOutput, OutputTail, PolicyDecision, ToolCallState,
    ToolCallView, ToolEffect, TranscriptEntry,
};

use super::{at, id, text};

/// A running test command and a write waiting for approval.
pub(super) fn live_tools() -> Result<Vec<TranscriptEntry>, Error> {
    let output = LiveOutput {
        stdout: OutputTail {
            data: b"running 12 tests\ntest palette::fuzzy ... ok\ntest dock::tree ... ok\n"
                .to_vec(),
            start: 0,
            end: 64,
        },
        ..LiveOutput::default()
    };
    let running = ToolCallView {
        id: ToolCallId::from_bytes(id(7, 2)),
        round: 1,
        ordinal: 0,
        tool: "run_command".into(),
        effects: vec![ToolEffect::RunProcess],
        args: text(r#"{"command":"cargo nextest run -p hn-code-gui"}"#),
        decision: PolicyDecision::RuleAllowed,
        matched_rule: None,
        requested_at: at(-1)?,
        approval: None,
        state: ToolCallState::Running {
            attempt: AttemptId::from_bytes(id(8, 1)),
            deadline_ms: 600_000,
            started_at: at(-1)?,
            output,
        },
    };
    let args = r#"{"path":"crates/binaries/gui/src/palette/mod.rs","content":"//! Palette.\n"}"#;
    let waiting = ToolCallView {
        id: ToolCallId::from_bytes(id(7, 3)),
        round: 1,
        ordinal: 1,
        tool: "write".into(),
        effects: vec![ToolEffect::WriteWorkspace],
        args: text(args),
        decision: PolicyDecision::NeedsApproval,
        matched_rule: None,
        requested_at: at(-1)?,
        approval: Some(ApprovalView {
            id: ApprovalId::from_bytes(id(9, 1)),
            tool: "write".into(),
            effects: vec![ToolEffect::WriteWorkspace],
            args_preview: args.into(),
            args: None,
            timeout_at: None,
            requested_at: at(-1)?,
            state: ApprovalCardState::Pending,
        }),
        state: ToolCallState::Requested,
    };
    Ok(vec![
        TranscriptEntry::Tool(Box::new(running)),
        TranscriptEntry::Tool(Box::new(waiting)),
    ])
}
