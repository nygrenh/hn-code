//! Tool calls: one disclosure row each, or the approval card while one is asked.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_present::ToolKind;
use client_state::view::{
    ApprovalView, ContentView, LiveOutput, ToolCallState, ToolCallView, ToolResultView, ToolStatus,
    TurnView,
};
use iced::widget::{Space, column, row};
use iced::{Element, Fill};

use crate::app::Message;
use crate::approvals::{self, CardCx};
use crate::diff::{self, DiffLine};
use crate::icons::Icon;
use crate::ui::{CodeBlock, Ctx, DiffView, Spacing, Tone, ToolResult, ToolRow};

use super::entries::TranscriptCtx;
use super::keys::{RowId, RowKey};
use super::prepared::{PreparedTurn, tool_output};

/// Output lines shown while a tool runs.
pub(crate) const LIVE_LINES: usize = 12;
/// Diff rows shown before the rest is offered.
const DIFF_ROWS: usize = 40;
/// Diff rows an approval card previews before the rest is offered.
pub(crate) const PREVIEW_ROWS: usize = 12;

/// The last `max` lines of `data`, decoded lossily.
pub(crate) fn tail_lines(data: &[u8], max: usize) -> String {
    let text = String::from_utf8_lossy(data);
    let text = text.trim_end_matches('\n');
    let lines: Vec<&str> = text.lines().collect();
    let skip = lines.len().saturating_sub(max);
    lines.get(skip..).unwrap_or_default().join("\n")
}

/// The icon in front of a tool's row or approval question.
pub(crate) const fn icon_of(kind: ToolKind) -> Icon {
    match kind {
        ToolKind::Read => Icon::File,
        ToolKind::Search | ToolKind::Find => Icon::Search,
        ToolKind::Edit | ToolKind::Write => Icon::Pencil,
        ToolKind::Run => Icon::Terminal,
        ToolKind::Script => Icon::FileCode,
        ToolKind::Other => Icon::Sliders,
    }
}

fn live_text(output: &LiveOutput) -> String {
    [&output.stdout.data, &output.stderr.data]
        .into_iter()
        .map(|data| tail_lines(data, LIVE_LINES))
        .filter(|tail| !tail.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The tone and mark of a finished call's result.
pub(crate) fn status_look(status: ToolStatus) -> (Tone, Option<Icon>) {
    match status {
        // Routine success is quiet; green is for a result that needs noticing.
        ToolStatus::Ok => (Tone::Neutral, Some(Icon::Check)),
        ToolStatus::Error | ToolStatus::TimedOut | ToolStatus::Interrupted => {
            (Tone::Danger, Some(Icon::CircleX))
        }
        _ => (Tone::Warning, Some(Icon::Alert)),
    }
}

/// How a finished call reads at the end of its row.
fn finished(kind: ToolKind, r: &ToolResultView, lines: &[DiffLine]) -> Option<ToolResult> {
    let (added, removed) = match &r.diff {
        Some(diff) => (diff.insertions as usize, diff.deletions as usize),
        None => crate::diff::stats(lines),
    };
    if r.status == ToolStatus::Ok && added + removed > 0 {
        return Some(ToolResult::Changes { added, removed });
    }
    let said = client_present::tool_result(kind, r.status, r.exit_code)?;
    let (tone, icon) = status_look(r.status);
    Some(ToolResult::Text {
        label: said.headline.into_owned(),
        tone,
        icon,
    })
}

/// What opens under a finished row: the change, else the output, else why it failed.
fn details<'a>(
    cx: TranscriptCtx<'a>,
    t: &ToolCallView,
    r: &ToolResultView,
    lines: &[DiffLine],
    (more, prepared): (RowKey, Option<&PreparedTurn>),
) -> Option<Element<'a, Message>> {
    let l = cx.look;
    let showing_all = cx.toggled.contains(&more);
    if !lines.is_empty() {
        let view = DiffView::new(lines);
        let view = if showing_all {
            view
        } else {
            view.limit(DIFF_ROWS, Message::ToggleRow(more))
        };
        return Some(view.view(l));
    }
    let text = tool_output(r);
    (!text.is_empty()).then(|| {
        let text = prepared
            .and_then(|turn| turn.output(t.id))
            .map_or_else(|| Arc::from(text), Arc::clone);
        CodeBlock::new(l, text, format!("{}:{}", cx.session.id(), t.id))
            .fold(showing_all, Message::ToggleRow(more))
            .into()
    })
}

fn change(t: &ToolCallView) -> Vec<DiffLine> {
    client_present::tool_change(t)
        .map(|(before, after)| diff::between(&before, &after))
        .unwrap_or_default()
}

/// The card of a pending approval, with the change it would make.
pub(super) fn approval_card<'a>(
    cx: TranscriptCtx<'a>,
    t: &'a ToolCallView,
    a: &'a ApprovalView,
    line: Option<String>,
) -> Element<'a, Message> {
    let l = cx.look;
    let card = CardCx {
        look: l,
        session: cx.session,
        layers: cx.layers,
        model: cx.model,
        approvals: cx.approvals,
        toggled: cx.toggled,
        connected: cx.connected,
    };
    let more = RowKey {
        session: cx.session,
        row: RowId::ToolMore(t.id),
    };
    // The stored diff takes the place of the new text, unless it could not be read.
    let failed = matches!(
        cx.approvals.exact((cx.session, a.id)),
        Some(approvals::Exact::Failed)
    );
    let lines = if a.proposed_diff.is_none() || failed {
        change(t)
    } else {
        Vec::new()
    };
    let preview = (!lines.is_empty()).then(|| {
        let view = DiffView::new(&lines);
        let view = if cx.toggled.contains(&more) {
            view
        } else {
            view.limit(PREVIEW_ROWS, Message::ToggleRow(more))
        };
        view.view(l)
    });
    approvals::card(card, t, a, preview, line)
}

/// One tool call: its disclosure row, or the approval card while it is asked.
pub(super) fn view<'a>(
    cx: TranscriptCtx<'a>,
    prepared: Option<&PreparedTurn>,
    turn: &'a TurnView,
    t: &'a ToolCallView,
) -> Element<'a, Message> {
    let l = cx.look;
    let kind = client_present::tool_kind(&t.tool);
    if kind == ToolKind::Script {
        return super::script::view(cx, prepared, turn, t);
    }
    if let Some(a) = t.approval.as_ref().filter(|a| a.is_pending()) {
        return approval_card(cx, t, a, None);
    }
    let key = |row| RowKey {
        session: cx.session,
        row,
    };
    let (toggle, more) = (key(RowId::Tool(t.id)), key(RowId::ToolMore(t.id)));
    let subject = client_present::tool_line(t);
    let lines = change(t);
    let done = matches!(t.state, ToolCallState::Completed(_));
    let head = ToolRow::new(
        icon_of(kind),
        client_present::tool_verb(kind, done),
        subject,
    );
    let line: Element<'a, Message> = match &t.state {
        ToolCallState::Requested => head.view(l),
        ToolCallState::Running { output, .. } => {
            let live = live_text(output);
            let head = head.result(ToolResult::Running { elapsed: None }).view(l);
            if live.is_empty() {
                head
            } else {
                let block = CodeBlock::new(l, live, format!("{}:{}", cx.session.id(), t.id));
                column![
                    head,
                    row![Space::new().width(l.space(Spacing::Xl)), block].width(Fill)
                ]
                .spacing(l.space(Spacing::Xs))
                .into()
            }
        }
        ToolCallState::Completed(r) => {
            let head = match finished(kind, r, &lines) {
                Some(result) => head.result(result),
                None => head,
            };
            match details(cx, t, r, &lines, (more, prepared)) {
                Some(body) => head
                    .disclosure(cx.toggled.contains(&toggle), Message::ToggleRow(toggle))
                    .body(crate::app::layers::gate(body, cx.layers.inline().is_none()))
                    .view(l),
                None => head.view(l),
            }
        }
    };
    match t
        .approval
        .as_ref()
        .and_then(|a| approvals::resolution(l, cx.model, cx.session, a))
    {
        Some(done) => column![line, row![Space::new().width(l.space(Spacing::Xl)), done]]
            .spacing(l.space(Spacing::Xxs))
            .into(),
        None => line,
    }
}
