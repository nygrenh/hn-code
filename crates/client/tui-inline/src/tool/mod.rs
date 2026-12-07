//! Rows of tool calls and workspace actions: header, status, output tail, diff.
use crate::prelude::*;

use client_present::{
    Case, approval_outcome, duration, effects, failure_class, plural, tool_status,
    workspace_action, workspace_outcome,
};
use client_state::view::{
    ApprovalCardState, ContentView, DiffSummaryView, FileChange, LiveOutput, OutputTail,
    ToolCallState, ToolCallView, ToolResultView, WorkspaceActionResult, WorkspaceActionState,
    WorkspaceActionView,
};

use crate::text::{cut_to_width, display_width, prefixed_rows, sanitize};

/// Output rows a running call or action shows.
const LIVE_OUTPUT_ROWS: usize = 5;
/// Output rows a finished call or action prints.
const FINAL_OUTPUT_ROWS: usize = 10;
/// Changed files a diff summary lists.
const DIFF_FILES: usize = 8;
/// Prefixes of a header's first and later rows.
const HEADER: (&str, &str) = ("● ", "  ");
/// Prefix of detail rows.
const DETAIL: (&str, &str) = ("  ", "  ");
/// Prefix of diff file rows.
const FILE: (&str, &str) = ("    ", "    ");
/// Prefix of output rows.
const OUTPUT: (&str, &str) = ("  │ ", "  │ ");

/// Rows of one tool call in its current state.
pub(crate) fn tool_rows(call: &ToolCallView, width: WrapWidth) -> Vec<Row> {
    let mut rows = header(&call.tool, &args_summary(&call.args), width);
    if let Some(approval) = &call.approval {
        let line = match &approval.state {
            ApprovalCardState::Pending => String::from("awaiting approval"),
            ApprovalCardState::Resolved(resolution) => match &resolution.reason {
                Some(reason) if !reason.is_empty() => {
                    format!(
                        "{}: {reason}",
                        approval_outcome(resolution.outcome).headline(Case::Lower)
                    )
                }
                _ => approval_outcome(resolution.outcome)
                    .headline(Case::Lower)
                    .to_owned(),
            },
        };
        rows.extend(detail(&line, width));
    }
    match &call.state {
        ToolCallState::Requested if call.approval.is_none() => {
            rows.extend(detail("requested", width));
        }
        ToolCallState::Requested => {}
        ToolCallState::Running { output, .. } => {
            rows.extend(detail(&running_text(output), width));
            rows.extend(live_output(output, width));
        }
        ToolCallState::Completed(result) => rows.extend(result_rows(result, width)),
    }
    rows
}

/// Rows of one workspace action in its current state.
pub(crate) fn action_rows(action: &WorkspaceActionView, width: WrapWidth) -> Vec<Row> {
    let title = format!("{}:", workspace_action(action.action).headline(Case::Lower));
    let mut rows = header(&title, &one_line(&action.summary), width);
    match &action.state {
        WorkspaceActionState::Running(output) => {
            rows.extend(detail(&running_text(output), width));
            rows.extend(live_output(output, width));
        }
        WorkspaceActionState::Finished(result) => rows.extend(action_result_rows(result, width)),
    }
    rows
}

/// The arguments on one line, whitespace collapsed.
pub(crate) fn args_summary(args: &ContentView) -> String {
    match args {
        ContentView::Inline(text) => one_line(text),
        ContentView::Blob { preview, .. } => format!("{} …", one_line(preview)),
    }
}

fn one_line(text: &str) -> String {
    sanitize(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn header(title: &str, args: &str, width: WrapWidth) -> Vec<Row> {
    let text = if args.is_empty() {
        title.to_owned()
    } else {
        format!("{title} {args}")
    };
    // A header is one row; long arguments are cut.
    let prefix = display_width(HEADER.0);
    let inner = width.shrink(prefix);
    let cut = match inner.columns() {
        Some(columns) if display_width(&text) > columns => {
            let mut short = cut_to_width(&text, columns.saturating_sub(1));
            short.push('…');
            short
        }
        _ => text,
    };
    prefixed_rows(&cut, width, RowStyle::Bold, HEADER)
}

fn detail(text: &str, width: WrapWidth) -> Vec<Row> {
    prefixed_rows(text, width, RowStyle::Dim, DETAIL)
}

fn running_text(output: &LiveOutput) -> String {
    if output.lossy {
        String::from("running (live output incomplete)")
    } else {
        String::from("running")
    }
}

fn result_rows(result: &ToolResultView, width: WrapWidth) -> Vec<Row> {
    let mut parts = vec![tool_status(result.status).headline(Case::Lower)];
    if let Some(code) = result.exit_code {
        parts.push(format!("exit {code}"));
    }
    if let Some(ms) = result.duration_ms {
        parts.push(duration(ms));
    }
    if result.truncated {
        parts.push(String::from("output truncated"));
    }
    let mut rows = detail(&parts.join(" · "), width);
    let output = if result.output_preview.is_empty() {
        &result.summary
    } else {
        &result.output_preview
    };
    rows.extend(output_rows(
        output,
        width,
        FINAL_OUTPUT_ROWS,
        RowStyle::Plain,
    ));
    if let Some(diff) = &result.diff {
        rows.extend(diff_rows(diff, width));
    }
    rows
}

fn action_result_rows(result: &WorkspaceActionResult, width: WrapWidth) -> Vec<Row> {
    let mut parts = vec![workspace_outcome(result.outcome).headline(Case::Lower)];
    if let Some(class) = result.failure_class {
        parts.push(failure_class(class, None).headline(Case::Lower));
    }
    if let Some(code) = result.exit_code {
        parts.push(format!("exit {code}"));
    }
    parts.push(duration(result.duration_ms));
    if let (Some(before), Some(after)) = (&result.revision_before, &result.revision_after)
        && before != after
    {
        parts.push(format!("{} → {}", short_rev(before), short_rev(after)));
    }
    if let Some(effect) = result.effects {
        parts.push(effects(effect).headline(Case::Lower));
    }
    let mut rows = detail(&parts.join(" · "), width);
    rows.extend(output_rows(
        &result.output_preview,
        width,
        FINAL_OUTPUT_ROWS,
        RowStyle::Plain,
    ));
    if let Some(diff) = &result.diff {
        rows.extend(diff_rows(diff, width));
    }
    rows
}

fn short_rev(revision: &str) -> &str {
    revision.get(..8).unwrap_or(revision)
}

fn live_output(output: &LiveOutput, width: WrapWidth) -> Vec<Row> {
    let mut rows = output_rows(
        &tail_text(&output.stdout),
        width,
        usize::MAX,
        RowStyle::Plain,
    );
    rows.extend(output_rows(
        &tail_text(&output.stderr),
        width,
        usize::MAX,
        RowStyle::Dim,
    ));
    let skip = rows.len().saturating_sub(LIVE_OUTPUT_ROWS);
    rows.split_off(skip)
}

fn tail_text(tail: &OutputTail) -> String {
    String::from_utf8_lossy(&tail.data).into_owned()
}

/// The last `max` rows of `text`, marked when earlier rows are left out.
fn output_rows(text: &str, width: WrapWidth, max: usize, style: RowStyle) -> Vec<Row> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    let mut rows = prefixed_rows(text, width, style, OUTPUT);
    if rows.len() > max {
        let hidden = rows.len() - max;
        rows = rows.split_off(hidden);
        rows.splice(
            0..0,
            prefixed_rows(
                &format!("… {hidden} earlier rows"),
                width,
                RowStyle::Dim,
                OUTPUT,
            ),
        );
    }
    rows
}

fn diff_rows(diff: &DiffSummaryView, width: WrapWidth) -> Vec<Row> {
    let mut rows = detail(
        &format!(
            "{} changed, +{} −{}",
            plural(u64::from(diff.files_total), "file", "files"),
            diff.insertions,
            diff.deletions
        ),
        width,
    );
    for file in diff.files.iter().take(DIFF_FILES) {
        let line = format!(
            "{} {} +{} −{}",
            change_letter(file.change),
            file.path,
            file.insertions,
            file.deletions
        );
        rows.extend(prefixed_rows(&line, width, RowStyle::Dim, FILE));
    }
    let listed = diff.files.len().min(DIFF_FILES);
    let more = usize::try_from(diff.files_total)
        .unwrap_or(usize::MAX)
        .saturating_sub(listed);
    if more > 0 {
        rows.extend(prefixed_rows(
            &format!("… {more} more"),
            width,
            RowStyle::Dim,
            FILE,
        ));
    }
    rows
}

const fn change_letter(change: FileChange) -> char {
    match change {
        FileChange::Added => 'A',
        FileChange::Modified => 'M',
        FileChange::Deleted => 'D',
        FileChange::Renamed => 'R',
        FileChange::Unknown(_) => '?',
    }
}
