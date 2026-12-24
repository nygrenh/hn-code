//! Sample tool rows: live output and a pending approval.
use crate::prelude::*;

use client_state::re_exports::{
    ApprovalId, AttemptId, BlobDigest, ToolCallId, ToolDeadline, ToolOrigin, ToolSubject,
};
use client_state::view::{
    AllowRule, ApprovalCardState, ApprovalView, ChildSummaryView, ContentView, LiveOutput,
    OutputTail, PolicyDecision, RuleMatcher, ToolCallState, ToolCallView, ToolEffect,
    TranscriptEntry,
};

use super::{at, id, text};

fn bounded<T>(text: &str) -> Result<T, Error>
where
    T: for<'a> TryFrom<&'a str, Error: std::error::Error + Send + Sync + 'static>,
{
    T::try_from(text).map_err(|error| gui_err!(LocalState, "demo text is too long", error))
}

/// A call of the model that policy let through.
pub(super) fn call(
    id: ToolCallId,
    tool: &str,
    effect: ToolEffect,
    args: &str,
    state: ToolCallState,
) -> Result<ToolCallView, Error> {
    Ok(ToolCallView {
        id,
        round: 1,
        ordinal: 0,
        origin: ToolOrigin::Model {
            provider_call_id: bounded("call")?,
            ordinal: 0,
        },
        subject: ToolSubject::Other(bounded(tool)?),
        args_digest: BlobDigest::of(args.as_bytes()),
        args_size: args.len() as u64,
        environment: None,
        requested_seq: 1,
        child_summary: ChildSummaryView::default(),
        tool: tool.into(),
        effects: vec![effect],
        args: text(args),
        decision: PolicyDecision::RuleAllowed,
        matched_rule: None,
        requested_at: at(-1)?,
        approval: None,
        state,
    })
}

/// Makes `call` wait for `approval`, which may be remembered as one of `offers`.
pub(super) fn pending(call: &mut ToolCallView, approval: ApprovalId, offers: Vec<AllowRule>) {
    let args_preview = match &call.args {
        ContentView::Inline(text) => text.clone(),
        ContentView::Blob { preview, .. } => preview.clone(),
    };
    call.decision = PolicyDecision::NeedsApproval;
    call.approval = Some(ApprovalView {
        id: approval,
        tool: call.tool.clone(),
        effects: call.effects.clone(),
        args_preview,
        args: None,
        proposed_diff: None,
        timeout_at: None,
        args_digest: call.args_digest,
        args_size: call.args_size,
        environment: call.environment,
        remember_scopes: offers,
        requested_seq: call.requested_seq,
        requested_at: call.requested_at,
        state: ApprovalCardState::Pending,
        answered_ahead: false,
    });
}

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
    let running = call(
        ToolCallId::from_bytes(id(7, 2)),
        "run_command",
        ToolEffect::RunProcess,
        r#"{"command":"cargo nextest run -p hn-code-gui"}"#,
        ToolCallState::Running {
            attempt: AttemptId::from_bytes(id(8, 1)),
            deadline_ms: 600_000,
            deadline_class: ToolDeadline::Native,
            started_at: at(-1)?,
            output,
        },
    )?;
    let path = "crates/binaries/gui/src/palette/mod.rs";
    let mut waiting = call(
        ToolCallId::from_bytes(id(7, 3)),
        "write",
        ToolEffect::WriteWorkspace,
        &format!(r#"{{"path":"{path}","content":"//! Palette.\n"}}"#),
        ToolCallState::Requested,
    )?;
    waiting.ordinal = 1;
    let rule = |matcher| AllowRule {
        tool: "write".into(),
        effect: ToolEffect::WriteWorkspace,
        matcher,
        environment: None,
    };
    pending(
        &mut waiting,
        ApprovalId::from_bytes(id(9, 1)),
        vec![
            rule(RuleMatcher::PathGlob(path.into())),
            rule(RuleMatcher::Any),
        ],
    );
    Ok(vec![
        TranscriptEntry::Tool(Box::new(running)),
        TranscriptEntry::Tool(Box::new(waiting)),
    ])
}
