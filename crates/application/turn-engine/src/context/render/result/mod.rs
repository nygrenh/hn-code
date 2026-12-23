//! The text the model reads as the result of one script call.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::CallIdPrefix;
use session::{
    ToolCallRecord,
    re_exports::{ChildDigest, ChildGroup, RecordEffects, ToolStatus},
};

use super::super::BlobTexts;

/// Header, bounded output preview, then the error and the child digest.
///
/// Every part is bounded where it was stored, so nothing here cuts the error or digest.
/// A call without a recorded end gets a synthesized result.
pub(super) fn tool_result(call: &ToolCallRecord, texts: &BlobTexts) -> String {
    let ok = call.status == Some(ToolStatus::Ok);
    let mut lines = vec![header(call)];
    output(call, texts, ok, &mut lines);
    lines.extend(
        call.summary
            .iter()
            .filter(|text| !text.is_empty())
            .map(|text| text.as_str().to_owned()),
    );
    let ran = match &call.child_digest {
        Some(digest) => {
            children(call, digest, ok, &mut lines);
            digest.total > 0
        }
        None => false,
    };
    if !ok && !ran && call.status.is_some() {
        lines.push("No tool calls ran.".to_owned());
    }
    lines.join("\n")
}

fn header(call: &ToolCallRecord) -> String {
    let mut header = match call.status {
        Some(ToolStatus::Ok) => "ok",
        None | Some(ToolStatus::Interrupted) => "tool call was interrupted and has no result",
        Some(ToolStatus::Cancelled) => "tool call was cancelled",
        Some(ToolStatus::Error) => "tool call failed",
        Some(ToolStatus::TimedOut) => "tool call timed out",
        Some(ToolStatus::NotPermitted) => "tool call is not permitted",
        Some(ToolStatus::Denied) => "tool call was denied",
        Some(ToolStatus::ApprovalTimedOut) => "tool call approval timed out",
        Some(ToolStatus::WorkspaceBusy) => "tool call failed: the workspace stayed busy",
        Some(ToolStatus::ResourceBusy) => "tool call failed: a resource stayed busy",
        Some(ToolStatus::EnvironmentChanged) => "tool call failed: the command environment changed",
        Some(ToolStatus::Unknown(_)) => "tool call ended with an unknown status",
    }
    .to_owned();
    if let Some(ms) = call.duration_ms {
        header.push_str(&format!("; {}.{} s", ms / 1000, ms % 1000 / 100));
    }
    if let Some(digest) = &call.child_digest {
        header.push_str(&format!("; {}", counted(digest.total, "inner call")));
    }
    header
}

fn output(call: &ToolCallRecord, texts: &BlobTexts, ok: bool, lines: &mut Vec<String>) {
    let stored = call
        .output_preview
        .as_ref()
        .map(|text| text.as_str())
        .or_else(|| Some(call.capture.as_ref()?.inline.as_ref()?.as_str()));
    let blob = call.output.as_ref();
    let loaded = blob
        .filter(|_| stored.is_none())
        .and_then(|blob| texts.get(blob.digest))
        .map(|(text, _)| text);
    let whole = stored.or(loaded).unwrap_or_default();
    let end = whole.floor_char_boundary(whole.len().min(agent::MAX_TOOL_PREVIEW_BYTES));
    let shown = whole.get(..end).unwrap_or_default();
    let capture = call.capture.as_ref();
    let captured = capture
        .map(|capture| capture.retained_bytes)
        .or(blob.map(|blob| blob.size))
        .unwrap_or(0);
    if !shown.is_empty() {
        lines.push(
            if ok {
                "[stdout]"
            } else {
                "[stdout before error]"
            }
            .to_owned(),
        );
        lines.push(shown.trim_end_matches('\n').to_owned());
    }
    let lost = call.output_truncated || capture.is_some_and(|capture| capture.loss.is_some());
    let shown = u64::try_from(shown.len()).unwrap_or(u64::MAX);
    if !lost && captured <= shown {
        return;
    }
    let original = capture.and_then(|capture| capture.total_bytes).map_or_else(
        || {
            if lost {
                ", more was printed".to_owned()
            } else {
                String::new()
            }
        },
        |total| format!(" of {total} printed"),
    );
    let mut note = format!("[stdout truncated: {captured} bytes captured{original}");
    if captured > 0 {
        note.push_str(&format!(
            ". Do not print them all again: filter them in a new script, for example \
             print([line for line in recall(\"{}\")[\"text\"].splitlines() if \"error\" in line][:40])",
            CallIdPrefix::short(call.tool_call_id)
        ));
    }
    note.push(']');
    lines.push(note);
}

fn children(call: &ToolCallRecord, digest: &ChildDigest, ok: bool, lines: &mut Vec<String>) {
    let commands = |count| counted(count, "command");
    if !ok && digest.total > 0 {
        let counts = [
            (digest.ok, "ok"),
            (digest.error, "failed"),
            (digest.timed_out, "timed out"),
            (digest.denied, "denied"),
            (digest.approval_timed_out, "approval timed out"),
            (digest.not_permitted, "not permitted"),
            (digest.cancelled, "cancelled"),
            (digest.interrupted, "interrupted"),
            (digest.workspace_busy, "workspace busy"),
            (digest.resource_busy, "resource busy"),
            (digest.environment_changed, "environment changed"),
        ];
        let counts: Vec<String> = counts
            .iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, name)| format!("{count} {name}"))
            .collect();
        lines.push(format!(
            "Calls made before failure (effects are not undone): {} made, {} started; {}",
            digest.total,
            digest.started,
            counts.join(", ")
        ));
    }
    let summary = call.summary.as_ref().map_or("", |text| text.as_str());
    for child in digest.notable.iter() {
        let id = CallIdPrefix::short(child.id);
        // The script's own notes already name this call.
        if summary.contains(&format!("recall(\"{id}\")]")) {
            continue;
        }
        let exit = child
            .exit_code
            .map_or_else(String::new, |code| format!(", exit code {code}"));
        let effects = if child.partial_effects == RecordEffects::Possible {
            ", partial effects are possible"
        } else {
            ""
        };
        lines.push(format!(
            "- call {} {}: {}{exit}{effects} (id {})",
            child.ordinal,
            group(child.group),
            status(child.status),
            id
        ));
    }
    if digest.notable_omitted > 0 {
        lines.push(format!("- {} more not shown", digest.notable_omitted));
    }
    if digest.nonzero_exit > 0 {
        lines.push(format!("{} exited nonzero", commands(digest.nonzero_exit)));
    }
    if digest.partial_effects == RecordEffects::Possible {
        lines.push("Partial effects are possible; check before retrying.".to_owned());
    }
    if digest.unreleased_effects > 0 {
        let names: Vec<&str> = digest
            .unreleased_first_names
            .iter()
            .map(|name| name.as_str())
            .collect();
        lines.push(format!(
            "{} never awaited and did not run: {}",
            counted(digest.unreleased_effects, "call"),
            names.join(", ")
        ));
    }
    if digest.undelivered > 0 {
        lines.push(format!(
            "{} ended without the script reading the result",
            counted(digest.undelivered, "call")
        ));
    }
    if digest.notable_omitted > 0 || (!ok && digest.total > 0) {
        lines.push(format!(
            "[recent_calls(script_id=\"{}\") in a script lists its calls]",
            CallIdPrefix::short(call.tool_call_id)
        ));
    }
}

fn counted(count: u32, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

const fn group(group: ChildGroup) -> &'static str {
    match group {
        ChildGroup::ReadFile => "read_file",
        ChildGroup::Search => "search or find_files",
        ChildGroup::Edit => "edit",
        ChildGroup::Write => "write",
        ChildGroup::RunCommand => "run_command",
        ChildGroup::Other => "other tool",
    }
}

const fn status(status: ToolStatus) -> &'static str {
    match status {
        ToolStatus::Ok => "ok",
        ToolStatus::Error => "failed",
        ToolStatus::TimedOut => "timed out",
        ToolStatus::Cancelled => "cancelled",
        ToolStatus::Interrupted => "interrupted",
        ToolStatus::NotPermitted => "not permitted",
        ToolStatus::Denied => "denied",
        ToolStatus::ApprovalTimedOut => "approval timed out",
        ToolStatus::WorkspaceBusy => "workspace busy",
        ToolStatus::ResourceBusy => "resource busy",
        ToolStatus::EnvironmentChanged => "environment changed",
        ToolStatus::Unknown(_) => "unknown status",
    }
}
