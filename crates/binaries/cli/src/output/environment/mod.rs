//! A project's command environment as JSON and text. Values of variables are never known here.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::Timestamp;
use client_state::view::{
    CaptureStateView, CapturedEnvironmentView, EnvironmentSourceView, EnvironmentSummaryView,
    ProjectEnvironmentView, SourceState, StaleSource,
};
use serde_json::{Value, json};

use super::actor;

pub(crate) fn environment(view: &ProjectEnvironmentView, source: SourceState) -> Value {
    json!({
        "project": view.project.id().to_string(),
        "status": view.status.wire_name(),
        "source": match source {
            SourceState::Unknown => "unknown",
            SourceState::Current => "current",
            SourceState::Changed => "changed",
        },
        "environment": view.state.as_ref().map(|state| json!({
            "revision": state.revision,
            "shell": state.shell,
            "inputs": state.inputs,
            "captured": state.captured.as_ref().map(captured),
            "active": state.active.as_ref().map(|active| json!({
                "capture": captured(&active.captured),
                "accepts_changed_source": active.stale == StaleSource::Accept,
                "activated_at": active.activated_at.to_string(),
                "activated_by": actor(active.activated_by),
            })),
            "capture": capture(&state.capture),
            "updated_at": state.updated_at.to_string(),
        })),
    })
}

fn captured(captured: &CapturedEnvironmentView) -> Value {
    json!({
        "environment": captured.identity.to_string(),
        "source": captured.source.to_string(),
        "shell": captured.shell,
        "inputs": captured.inputs,
        "commit": captured.commit,
        "system": captured.system,
        "variables": captured.variables,
        "captured_at": captured.captured_at.to_string(),
    })
}

fn capture(capture: &CaptureStateView) -> Value {
    match capture {
        CaptureStateView::Idle => json!({ "state": "idle" }),
        CaptureStateView::Running { source, at, by } => json!({
            "state": "running",
            "source": source.to_string(),
            "started_at": at.to_string(),
            "by": actor(*by),
        }),
        CaptureStateView::Failed {
            problem,
            message,
            at,
        } => json!({
            "state": "failed",
            "problem": problem.wire_name(),
            "message": message,
            "ended_at": at.to_string(),
        }),
    }
}

pub(crate) fn environment_source(source: &EnvironmentSourceView) -> Value {
    json!({
        "project": source.project.id().to_string(),
        "source": source.source.to_string(),
        "commit": source.commit,
        "inputs": source.inputs,
        "files": source.files,
        "files_total": source.files_total,
        "variables": source.variables,
    })
}

pub(super) fn environment_summary(summary: &EnvironmentSummaryView) -> Value {
    json!({
        "revision": summary.revision,
        "captured": summary.captured.map(|identity| identity.to_string()),
        "active": summary.active.map(|identity| identity.to_string()),
        "capture": summary.capture.wire_name(),
    })
}

/// The state as lines: what commands use, the settings, a waiting capture, the last attempt.
pub(crate) fn environment_text(
    view: &ProjectEnvironmentView,
    source: SourceState,
    now: Timestamp,
) -> Vec<String> {
    let mut lines = vec![sentence(&client_present::environment_state(view, source))];
    let when = |at| client_present::ago(now, at);
    let Some(state) = &view.state else {
        lines.push(format!(
            "Set it up with `hn-code projects env configure {}`.",
            view.project.id()
        ));
        return lines;
    };
    if let Some(active) = view.active() {
        lines.extend(facts(&active.captured));
    }
    lines.push(format!("Next capture, dev shell: {}", state.shell));
    lines.push(format!(
        "Next capture, inputs: {}",
        client_present::all_inputs(&state.inputs)
    ));
    if let Some(waiting) = view.waiting() {
        lines.push(sentence(&client_present::waiting_capture(waiting, when)));
        lines.extend(facts(waiting));
    }
    lines.extend(
        client_present::capture_state(&state.capture, when)
            .as_ref()
            .map(sentence),
    );
    lines
}

fn facts(captured: &CapturedEnvironmentView) -> impl Iterator<Item = String> {
    client_present::capture_facts(captured)
        .into_iter()
        .map(|(label, value)| format!("  {label}: {value}"))
}

fn sentence(wording: &client_present::Wording) -> String {
    match &wording.detail {
        Some(detail) => format!("{}. {detail}", wording.headline),
        None => wording.headline.to_string(),
    }
}
