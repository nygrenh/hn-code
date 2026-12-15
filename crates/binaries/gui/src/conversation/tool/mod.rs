//! Tool rows: status line, live or final output, and the approval card or its outcome.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::IconSize;

use crate::theme::{Control, Radius, Type};

use crate::ui::Spacing;

use client_state::view::{ContentView, LiveOutput, ToolCallState, ToolCallView, ToolStatus};
use iced::widget::{Space, column, container, row, text};
use iced::{Center, Color, Element, Fill};

use crate::app::Message;
use crate::approvals::{self, CardCx};
use crate::icons::{Icon, icon};
use crate::theme;
use crate::ui::{Ctx, MONO};

use super::entries::TranscriptCtx;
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
pub(crate) fn output_block<'a>(l: Ctx, body: String, color: Color) -> Element<'a, Message> {
    let p = l.pal;
    container(
        text(body)
            .font(MONO)
            .size(l.text_size(Type::Code))
            .color(color)
            .line_height(Type::Code.style().line),
    )
    .width(Fill)
    .padding([l.space(Spacing::Md), l.space(Spacing::Lg)])
    .style(theme::bordered(p, p.code_bg, l.radius(Radius::Md)))
    .into()
}

fn live_output<'a>(l: Ctx, output: &LiveOutput) -> Option<Element<'a, Message>> {
    let p = l.pal;
    let out = tail_lines(&output.stdout.data, LIVE_LINES);
    let err = tail_lines(&output.stderr.data, LIVE_LINES);
    let mut col = column![].spacing(l.space(Spacing::Sm));
    for (tail, data, color, label) in [
        (out, &output.stdout.data, p.muted, "Copy buffered output"),
        (
            err,
            &output.stderr.data,
            p.red,
            "Copy buffered error output",
        ),
    ] {
        if !tail.is_empty() {
            col = col.push(output_block(l, tail, color));
            if let Some(copy) = super::copy_action(label, &String::from_utf8_lossy(data)) {
                col = col.push(copy.view(l));
            }
        }
    }
    if output.lossy {
        col = col.push(l.label("Some output was skipped", Type::Caption, p.faint));
    }
    (!output.stdout.data.is_empty() || !output.stderr.data.is_empty() || output.lossy)
        .then(|| col.into())
}

/// One tool call: status line, then output, then a pending approval card.
pub(super) fn view<'a>(cx: TranscriptCtx<'a>, t: &'a ToolCallView) -> Element<'a, Message> {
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
    let preview = match &t.state {
        ToolCallState::Completed(r) if !r.output_preview.is_empty() => {
            Some(r.output_preview.as_str())
        }
        ToolCallState::Requested | ToolCallState::Running { .. } | ToolCallState::Completed(_) => {
            None
        }
    };
    let open = cx.toggled.contains(&key);
    let head = row![
        l.status_dot(color, Control::Dot, pulse),
        icon(Icon::Terminal, l.icon_size(IconSize::Sm), p.muted),
        crate::ui::Line::new(l, t.tool.as_str())
            .font(MONO)
            .size(Type::Small),
        crate::ui::Line::new(l, args)
            .font(MONO)
            .width(Fill)
            .size(Type::Small)
            .color(p.faint),
        crate::ui::Line::new(l, detail)
            .size(Type::Small)
            .color(p.muted),
    ]
    .spacing(l.space(Spacing::Sm))
    .align_y(Center);
    let ordinary_input = cx.layers.inline().is_none();
    let mut col = column![head].spacing(l.space(Spacing::Sm));
    if let ToolCallState::Running { output, .. } = &t.state
        && let Some(out) = live_output(l, output)
    {
        col = col.push(out);
    }
    if let Some(preview) = preview {
        let block = crate::ui::CodeBlock::new(l, preview, format!("{}:{}", cx.session.id(), t.id))
            .fold(open, Message::ToggleRow(key));
        col = col.push(crate::app::layers::gate(block.into(), ordinary_input));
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
        col = col.push(row![Space::new().width(l.space(Spacing::Xl)), done]);
    }
    col.into()
}
