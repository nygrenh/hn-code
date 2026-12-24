//! Sample tool rows: live output and a pending approval.
use crate::prelude::*;

use client_state::re_exports::{
    ApprovalId, AttemptId, BlobDigest, ToolCallId, ToolDeadline, ToolOrigin, ToolSubject,
};
use client_state::view::{
    AllowRule, ApprovalCardState, ApprovalView, BlobRefView, ChildSummaryView, ContentView,
    DiffFileView, DiffSummaryView, FileChange, LiveOutput, OutputTail, PolicyDecision, RuleMatcher,
    ToolCallState, ToolCallView, ToolEffect, TranscriptEntry,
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

/// The change the demo's waiting write proposes.
const PROPOSED: &str = "\
--- a/crates/binaries/gui/src/palette/mod.rs
+++ b/crates/binaries/gui/src/palette/mod.rs
@@ -1,3 +1,4 @@
-//! The palette.
+//! The command palette: every command, found by typing part of its name.
+#![forbid(unsafe_code)]
\x20
 use iced::widget::{column, text_input};
@@ -41,3 +42,2 @@
     let shown = matches(&self.query, commands);
-    // Old commands were listed twice.
     column![input, list(shown)].into()
";

/// Shows the sample change on the card that waits for it; nothing can read it here.
pub(crate) fn show_sample(app: &mut crate::app::App) {
    let Some(session) = app.active else {
        return;
    };
    for key in app.shown_approvals(session) {
        let call = app.approval_call(key);
        let diff = call
            .and_then(|call| call.approval.as_ref()?.proposed_diff.clone())
            .filter(|diff| diff.blob.digest == BlobDigest::of(PROPOSED.as_bytes()));
        if let Some(diff) = diff {
            app.approvals.show_sample(key, &diff, PROPOSED);
        }
    }
}

/// The stored summary of `text`, a diff of the file at `path`.
pub(crate) fn stored(
    path: &str,
    change: FileChange,
    text: &str,
    (insertions, deletions): (u32, u32),
) -> DiffSummaryView {
    DiffSummaryView {
        blob: BlobRefView {
            digest: BlobDigest::of(text.as_bytes()),
            size: text.len() as u64,
            media_type: "text/plain".into(),
        },
        files: vec![DiffFileView {
            path: path.into(),
            change,
            insertions,
            deletions,
        }],
        files_total: 1,
        insertions,
        deletions,
    }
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
    if let Some(approval) = &mut waiting.approval {
        let diff = stored(path, FileChange::Modified, PROPOSED, (2, 2));
        approval.proposed_diff = Some(diff);
    }
    Ok(vec![
        TranscriptEntry::Tool(Box::new(running)),
        TranscriptEntry::Tool(Box::new(waiting)),
    ])
}
