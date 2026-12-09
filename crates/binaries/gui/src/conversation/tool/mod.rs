//! Tool rows: status line, live or final output, and the approval card or its outcome.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{ContentView, LiveOutput, ToolCallState, ToolCallView, ToolStatus};
use iced::widget::{Space, button, column, container, row, text};
use iced::{Center, Color, Element, Fill};

use crate::anim::{chevron, reveal};
use crate::app::Message;
use crate::approvals::{self, CardCx};
use crate::icons::{Icon, icon};
use crate::theme;
use crate::ui::{Look, MONO};

use super::entries::Ctx;
use super::keys::{RowId, RowKey};

/// Output lines shown while a tool runs.
pub(crate) const LIVE_LINES: usize = 12;

/// The last `max` lines of `data`, decoded lossily.
pub(crate) fn tail_lines(data: &[u8], max: usize) -> String {
    let text = String::from_utf8_lossy(data);
    let text = text.trim_end_matches('\n');
    let lines: Vec<&str> = text.lines().collect();
    let skip = lines.len().saturating_sub(max);
    lines.get(skip..).unwrap_or_default().join("\n")
}

/// A monospace block of tool text.
pub(crate) fn output_block<'a>(l: Look, body: String, color: Color) -> Element<'a, Message> {
    let p = l.pal;
    container(
        text(body)
            .font(MONO)
            .size(l.code(12.0))
            .color(color)
            .line_height(1.4),
    )
    .width(Fill)
    .padding([8, 10])
    .style(theme::bordered(p, p.code_bg, theme::R_MD))
    .into()
}

fn live_output<'a>(l: Look, output: &LiveOutput) -> Option<Element<'a, Message>> {
    let p = l.pal;
    let out = tail_lines(&output.stdout.data, LIVE_LINES);
    let err = tail_lines(&output.stderr.data, LIVE_LINES);
    let mut col = column![].spacing(4);
    if !out.is_empty() {
        col = col.push(output_block(l, out, p.muted));
    }
    if !err.is_empty() {
        col = col.push(output_block(l, err, p.red));
    }
    if output.lossy {
        col = col.push(l.label("Some output was skipped", 11.0, p.faint));
    }
    (!output.stdout.data.is_empty() || !output.stderr.data.is_empty() || output.lossy)
        .then(|| col.into())
}

/// One tool call: status line, then output, then a pending approval card.
pub(super) fn view<'a>(cx: Ctx<'a>, t: &'a ToolCallView) -> Element<'a, Message> {
    let l = cx.look;
    let p = l.pal;
    let key = RowKey {
        session: cx.session,
        row: RowId::Tool(t.id),
    };
    let pending = t.approval.as_ref().filter(|a| a.is_pending());
    let (color, pulse, detail) = match &t.state {
        ToolCallState::Requested if pending.is_some() => {
            (p.amber, true, "awaiting approval".to_owned())
        }
        ToolCallState::Requested => (p.faint, false, "requested".to_owned()),
        ToolCallState::Running { .. } => (p.accent, true, "running".to_owned()),
        ToolCallState::Completed(r) => {
            let ok = r.status == ToolStatus::Ok;
            let text = if r.summary.is_empty() {
                client_present::tool_status(r.status).headline(client_present::Case::Lower)
            } else {
                r.summary.clone()
            };
            (if ok { p.green } else { p.red }, false, text)
        }
    };
    let args = match &t.args {
        ContentView::Inline(s) => s.as_str(),
        ContentView::Blob { preview, .. } => preview.as_str(),
    };
    let args: String = args.chars().take(120).collect();
    let preview = match &t.state {
        ToolCallState::Completed(r) if !r.output_preview.is_empty() => {
            Some(r.output_preview.as_str())
        }
        ToolCallState::Requested | ToolCallState::Running { .. } | ToolCallState::Completed(_) => {
            None
        }
    };
    let open = cx.toggled.contains(&key);
    let mut head = row![
        container(l.status_dot(color, 6.0, pulse))
            .width(12)
            .center_x(12),
        icon(Icon::Terminal, 13.0, p.muted),
        l.mono(t.tool.as_str(), 12.5, p.text),
        container(
            text(args)
                .font(MONO)
                .size(l.code(12.0))
                .color(p.faint)
                .wrapping(text::Wrapping::None)
        )
        .width(Fill)
        .clip(true),
        l.label(detail, 12.0, p.muted),
    ]
    .spacing(8)
    .align_y(Center);
    if preview.is_some() {
        head = head.push(chevron(12.0, p.faint, open, l.reduce));
    }
    let head: Element<'a, Message> = if preview.is_some() {
        button(head)
            .padding(0)
            .style(theme::ghost(p, false, theme::R_SM))
            .on_press(Message::ToggleRow(key))
            .into()
    } else {
        head.into()
    };
    let mut col = column![crate::app::layers::gate(head, cx.layers.inline().is_none())].spacing(6);
    if let ToolCallState::Running { output, .. } = &t.state
        && let Some(out) = live_output(l, output)
    {
        col = col.push(out);
    }
    if let Some(preview) = preview {
        col = col.push(reveal(
            output_block(l, preview.to_owned(), p.muted),
            open,
            l.reduce,
        ));
    }
    let card = CardCx {
        look: l,
        session: cx.session,
        layers: cx.layers,
        model: cx.model,
        connected: cx.connected,
    };
    if let Some(a) = pending {
        col = col.push(approvals::card(card, t, a));
    } else if let Some(done) = t
        .approval
        .as_ref()
        .and_then(|a| approvals::resolution(l, cx.model, cx.session, a))
    {
        col = col.push(row![Space::new().width(20), done]);
    }
    col.into()
}
