//! Printing results: JSON objects for `--json`, short text lines otherwise.
//!
//! The JSON shapes are the CLI's machine contract; field names follow the
//! view types. Ids print in their canonical text form.
use crate::prelude::*;

use std::io::Write;

use client_runtime::MasterEntry;
use client_state::view::{ProfileView, ProjectView, Replayed, SessionRow, WorkItemView};
use serde_json::{Value, json};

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

pub(crate) fn master(entry: &MasterEntry) -> Value {
    json!({
        "id": entry.id().to_string(),
        "label": entry.label(),
        "endpoints": entry.endpoints(),
        "auto_connect": entry.auto_connect(),
    })
}

pub(crate) fn project(project: &ProjectView) -> Value {
    json!({
        "id": project.id.id().to_string(),
        "name": project.name,
        "repo_path": project.repo_path,
        "default_branch": project.default_branch,
        "archived": project.archived,
        "created_at": project.created_at.to_string(),
        "revision": project.revision,
    })
}

pub(crate) fn session(row: &SessionRow) -> Value {
    json!({
        "id": row.id.id().to_string(),
        "project": row.project.to_string(),
        "title": row.title,
        "title_source": row.title_source.to_string(),
        "status": row.status.to_string(),
        "archived": row.archived,
        "unavailable": row.unavailable,
        "last_activity": row.last_activity.to_string(),
        "head_seq": row.head_seq,
        "queued": row.queued,
        "pending_approvals": row.pending_approvals,
        "created_at": row.created_at.to_string(),
    })
}

pub(crate) fn profile(profile: &ProfileView) -> Value {
    json!({
        "id": profile.id.id().to_string(),
        "name": profile.name,
        "provider_kind": profile.provider_kind,
        "model": profile.model,
        "base_url": profile.base_url,
        "max_output_tokens": profile.params.max_output_tokens,
        "temperature_milli": profile.params.temperature_milli,
        "reasoning": profile.params.reasoning.map(|level| level.to_string()),
        "has_secret": profile.has_secret,
        "revision": profile.revision,
    })
}

pub(crate) fn item(item: &WorkItemView) -> Value {
    json!({
        "id": item.id.id().to_string(),
        "kind": item.kind.to_string(),
        "lane": item.lane.to_string(),
        "state": item.state.to_string(),
        "position": item.position,
        "preview": item.preview,
        "revision": item.revision,
    })
}

/// `id  name  details` text rows.
pub(crate) fn project_text(project: &ProjectView) -> String {
    let archived = if project.archived { "  (archived)" } else { "" };
    format!(
        "{}  {}  {} [{}]{archived}",
        project.id.id(),
        project.name,
        project.repo_path,
        project.default_branch
    )
}

pub(crate) fn session_text(row: &SessionRow) -> String {
    let title = if row.title.is_empty() {
        "(untitled)"
    } else {
        &row.title
    };
    format!(
        "{}  {:<9}  {}  {title}",
        row.id.id(),
        row.status.to_string(),
        row.last_activity
    )
}

pub(crate) fn profile_text(profile: &ProfileView) -> String {
    let key = if profile.has_secret {
        "key set"
    } else {
        "no key"
    };
    format!(
        "{}  {}  {}/{}  ({key})",
        profile.id.id(),
        profile.name,
        profile.provider_kind,
        profile.model
    )
}

pub(crate) fn master_text(entry: &MasterEntry) -> String {
    format!(
        "{}  {}  {}",
        entry.id(),
        entry.label(),
        entry.endpoints().join(", ")
    )
}
