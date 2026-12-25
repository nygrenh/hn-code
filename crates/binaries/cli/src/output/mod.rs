//! Printing results: JSON objects for `--json`, short text lines otherwise.
//!
//! The JSON shapes are the CLI's machine contract; field names follow the
//! view types. Ids print in their canonical text form.
use crate::prelude::*;

use client_present::{Case, project_name, session_name, session_status};

use std::io::Write;

use client_runtime::re_exports::{MasterState, RegistryRecord};
use client_state::re_exports::{ChildDigest, OutputLimit, ReplyCut};
use client_state::view::{
    Actor, ApprovalSummaryView, Delivery, DiffSummaryView, ProjectView, Replayed, SessionRow,
    WorkItemView, WorkspaceActionResult,
};
use serde_json::{Value, json};

use crate::approval::format_rule;
use crate::commands::approvals::Full;

pub(crate) use choice::{choice_record, choice_text, summary_choice};
pub(crate) use context::{context, context_lines};
pub(crate) use environment::{environment, environment_source, environment_text};
pub(crate) use files::{plain_json, scratch_entry, scratch_file, scratch_lines};
pub(crate) use money::{model_list, model_text, session_cost, usage_fields};
pub(crate) use plan::{plan, plan_decision};
pub(crate) use profile::{profile, profile_text};
pub(crate) use summary::{context_root, marker_lines, summary_lines, summary_run};

mod choice;
mod context;
mod environment;
mod files;
mod money;
mod plan;
mod profile;
mod summary;

/// Writes one line to stdout. A closed pipe is not an error: the reader left.
///
/// # Errors
///
/// [`ErrorKind::Runtime`] when stdout fails otherwise.
pub(crate) fn line(text: &str) -> Result<(), Error> {
    let mut out = std::io::stdout().lock();
    match writeln!(out, "{text}").and_then(|()| out.flush()) {
        Err(error) if error.kind() != std::io::ErrorKind::BrokenPipe => {
            Err(cli_err!(Runtime, "stdout cannot be written", error))
        }
        _ => Ok(()),
    }
}

/// Writes a human-only note to stderr, keeping stdout machine-clean.
///
/// # Errors
///
/// [`ErrorKind::Runtime`] when stderr fails; a closed pipe is not an error.
pub(crate) fn note(text: &str) -> Result<(), Error> {
    let mut err = std::io::stderr().lock();
    match writeln!(err, "{text}").and_then(|()| err.flush()) {
        Err(error) if error.kind() != std::io::ErrorKind::BrokenPipe => {
            Err(cli_err!(Runtime, "stderr cannot be written", error))
        }
        _ => Ok(()),
    }
}

/// Prints `rows` as lines, or `empty` as a note when there are none.
///
/// # Errors
///
/// As [`line`].
pub(crate) fn lines_or_note(rows: &[String], empty: &str) -> Result<(), Error> {
    if rows.is_empty() {
        return note(empty);
    }
    rows.iter().try_for_each(|row| line(row))
}

/// Writes one compact JSON value as a line.
///
/// # Errors
///
/// As [`line`].
pub(crate) fn json_line(value: &Value) -> Result<(), Error> {
    line(&value.to_string())
}

pub(crate) const fn replayed(replayed: Replayed) -> bool {
    matches!(replayed, Replayed::Yes)
}

pub(crate) fn master(record: &RegistryRecord) -> Value {
    json!({
        "id": record.master_id().to_string(),
        "label": record.label,
        "endpoints": record.endpoints,
        "auto_connect": record.auto_connect,
        "state": master_state(record.state),
        "added_at": record.added_at.to_string(),
        "last_ready_at": record.last_ready_at.map(|at| at.to_string()),
    })
}

/// What cut a turn's last reply off.
pub(crate) fn reply_cut(cut: ReplyCut) -> Value {
    let ReplyCut::OutputLimit {
        output_tokens,
        reasoning_tokens,
        limit,
    } = cut
    else {
        return json!({ "reason": "content_filter" });
    };
    let (limit, limit_tokens) = match limit {
        OutputLimit::Profile { tokens } => ("profile", Some(u64::from(tokens))),
        OutputLimit::ContextWindow { tokens } => ("context_window", Some(tokens)),
        OutputLimit::Provider => ("provider", None),
        OutputLimit::Unknown => ("unknown", None),
    };
    json!({
        "reason": "output_limit",
        "output_tokens": output_tokens,
        "reasoning_tokens": reasoning_tokens,
        "limit": limit,
        "limit_tokens": limit_tokens,
    })
}

/// `active` or `revoked`.
pub(crate) const fn master_state(state: MasterState) -> &'static str {
    match state {
        MasterState::Active => "active",
        MasterState::Revoked => "revoked",
    }
}

pub(crate) fn project(project: &ProjectView) -> Value {
    json!({
        "id": project.id.id().to_string(),
        "name": project.name,
        "repo_path": project.repo_path,
        "archived": project.archived,
        "created_at": project.created_at.to_string(),
        "revision": project.revision,
        "environment": project.environment.as_ref().map(environment::environment_summary),
    })
}

pub(crate) fn session(row: &SessionRow) -> Value {
    json!({
        "id": row.id.id().to_string(),
        "project": row.project.to_string(),
        "title": row.title,
        "title_source": row.title_source.wire_name(),
        "status": row.status.wire_name(),
        "archived": row.archived,
        "unavailable": row.unavailable,
        "last_activity": row.last_activity.to_string(),
        "head_seq": row.head_seq,
        "queued": row.queued,
        "pending_approvals": row.pending_approvals,
        "created_at": row.created_at.to_string(),
    })
}

pub(crate) fn item(item: &WorkItemView) -> Value {
    json!({
        "id": item.id.id().to_string(),
        "kind": item.kind.wire_name(),
        "lane": item.lane.wire_name(),
        "state": item.state.wire_name(),
        "position": item.position,
        "preview": item.preview,
        "revision": item.revision,
        "delivery": item.delivery.map(|delivery| match delivery {
            Delivery::Steer => "steer",
            Delivery::NextTurn => "next_turn",
        }),
        "turn": item.turn.map(|turn| turn.to_string()),
        "retry_of": item.retry_of.map(|item| item.to_string()),
        "failure_class": item.failure_class.map(|class| class.wire_name()),
    })
}

/// `{"device": id}` or `"master"`.
pub(crate) fn actor(actor: Actor) -> Value {
    match actor {
        Actor::Device(device) => json!({ "device": device.to_string() }),
        Actor::Master => json!("master"),
    }
}

/// `full` holds the complete arguments and the diff, when they were read.
pub(crate) fn approval(approval: &ApprovalSummaryView, full: &Full) -> Value {
    let proposed = approval
        .proposed_diff
        .as_ref()
        .map(|diff| proposed_diff(diff, full.diff.as_deref()));
    json!({
        "session": approval.session.id().to_string(),
        "approval": approval.approval.to_string(),
        "turn": approval.turn.to_string(),
        "tool_call": approval.call.to_string(),
        "tool": approval.tool,
        "effects": approval.effects.iter().map(|effect| effect.wire_name()).collect::<Vec<_>>(),
        "args_preview": approval.args_preview,
        "args": full.args,
        "args_complete": approval.args.is_none(),
        "args_size": approval.args_size,
        "environment": approval.environment.map(|identity| identity.to_string()),
        "remember": approval.remember_scopes.iter().map(format_rule).collect::<Vec<_>>(),
        "args_blob": approval.args.as_ref().map(|blob| blob.digest.to_string()),
        "proposed_diff": proposed,
        "requested_seq": approval.requested_seq,
        "requested_at": approval.requested_at.to_string(),
        "state": approval.state.wire_name(),
        "by": approval.by.map(actor),
    })
}

pub(crate) fn diff(diff: &DiffSummaryView) -> Value {
    let files: Vec<Value> = diff
        .files
        .iter()
        .map(|file| {
            json!({
                "path": file.path,
                "change": file.change.wire_name(),
                "insertions": file.insertions,
                "deletions": file.deletions,
            })
        })
        .collect();
    json!({
        "files_total": diff.files_total,
        "insertions": diff.insertions,
        "deletions": diff.deletions,
        "files": files,
    })
}

/// The change a waiting call proposes, with its text when it was read.
pub(crate) fn proposed_diff(summary: &DiffSummaryView, text: Option<&str>) -> Value {
    let mut value = diff(summary);
    if let Some(value) = value.as_object_mut() {
        value.insert("blob".into(), json!(summary.blob.digest.to_string()));
        value.insert("text".into(), json!(text));
    }
    value
}

/// What a script did with files itself, outside of its calls.
pub(crate) fn files(digest: &ChildDigest) -> Value {
    let files = &digest.files;
    json!({
        "read": files.files_read,
        "bytes_read": files.bytes_read,
        "listed": files.listings,
        "scratch_changes": files.scratch_writes,
        "scratch_bytes_written": files.scratch_bytes,
    })
}

pub(crate) fn action_result(result: &WorkspaceActionResult) -> Value {
    json!({
        "outcome": result.outcome.wire_name(),
        "failure_class": result.failure_class.map(|class| class.wire_name()),
        "exit_code": result.exit_code,
        "output_preview": result.output_preview,
        "duration_ms": result.duration_ms,
        "effects": result.effects.map(|effects| effects.wire_name()),
    })
}

/// `id  name  details` text rows.
pub(crate) fn project_text(project: &ProjectView) -> String {
    let archived = if project.archived { "  (archived)" } else { "" };
    format!(
        "{}  {}  {}{archived}",
        project.id.id(),
        project_name(&project.name),
        project.repo_path
    )
}

pub(crate) fn session_text(row: &SessionRow) -> String {
    let title = session_name(&row.title);
    format!(
        "{}  {:<9}  {}  {title}",
        row.id.id(),
        session_status(row.status).headline(Case::Lower),
        row.last_activity
    )
}

/// `label  id  state  last-ready  auto-connect` text rows.
pub(crate) fn master_text(record: &RegistryRecord) -> String {
    let ready = record
        .last_ready_at
        .map_or_else(|| String::from("never ready"), |at| format!("ready {at}"));
    let auto = if record.auto_connect {
        "auto-connect on"
    } else {
        "auto-connect off"
    };
    format!(
        "{}  {}  {ready}  {auto}",
        record.label,
        master_state(record.state),
    )
}
