//! Transcript rows: user messages, text and thinking blocks, tool calls and turn endings.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::SessionId;
use client_state::view::{
    BlockKind, BlockState, BlockView, ContentView, Q, ToolCallState, ToolCallView, ToolStatus,
    TranscriptEntry, TurnOutcome, TurnState, TurnView, UserMessageView,
};
use iced::widget::text::{LineHeight, Span};
use iced::widget::{Space, button, column, container, rich_text, row, span};
use iced::{Center, Color, Element, Fill, Font, border};

use crate::anim::{chevron, reveal};
use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::theme;
use crate::ui::{Look, MEDIUM, MONO, SEMIBOLD};

use super::inline::{Mark, runs};

/// What the rows need besides the turn.
#[derive(Clone, Copy, Debug)]
pub(super) struct Ctx<'a> {
    pub(super) look: Look,
    pub(super) session: Q<SessionId>,
    pub(super) toggled:
        &'a std::collections::HashSet<(Q<SessionId>, client_state::re_exports::BlockId)>,
}

fn rich<'a>(l: Look, s: &'a str, size: f32, color: Color) -> Element<'a, Message> {
    let p = l.pal;
    let size = l.ui(size);
    let spans: Vec<Span<'a, (), Font>> = runs(s)
        .into_iter()
        .map(|(mark, t)| match mark {
            Mark::Code => span(t)
                .font(MONO)
                .size(size - 1.5)
                .color(p.text)
                .background(p.raised)
                .border(border::rounded(4).color(p.border).width(1))
                .padding([1, 4]),
            Mark::Bold => span(t).size(size).font(SEMIBOLD).color(color),
            Mark::Plain => span(t).size(size).color(color),
        })
        .collect();
    rich_text(spans)
        .line_height(LineHeight::Relative(1.55))
        .width(Fill)
        .into()
}

fn content_text(c: &ContentView) -> (&str, bool) {
    match c {
        ContentView::Inline(s) => (s, false),
        ContentView::Blob { preview, .. } => (preview, true),
    }
}

fn user<'a>(l: Look, m: &'a UserMessageView) -> Element<'a, Message> {
    let p = l.pal;
    let (body, cut) = content_text(&m.content);
    let mut col = column![rich(l, body, 14.0, p.text)].spacing(6);
    if cut {
        col = col.push(l.label("(preview; full text is stored as a blob)", 11.5, p.faint));
    }
    for a in &m.attachments {
        col = col.push(
            row![
                icon(Icon::Paperclip, 12.0, p.muted),
                l.mono(a.name.as_str(), 11.5, p.muted)
            ]
            .spacing(6),
        );
    }
    container(col)
        .padding([12, 16])
        .width(Fill)
        .style(theme::card(p, 12.0))
        .into()
}

fn thinking<'a>(cx: Ctx<'a>, b: &'a BlockView, body: &'a str, live: bool) -> Element<'a, Message> {
    let l = cx.look;
    let p = l.pal;
    let open = cx.toggled.contains(&(cx.session, b.id));
    let title = if live { "Thinking…" } else { "Thought" };
    let head = button(
        row![
            chevron(13.0, p.faint, open, l.reduce),
            l.label(title, 13.0, p.muted)
        ]
        .spacing(6)
        .align_y(Center),
    )
    .padding([3, 6])
    .style(theme::ghost(p, false, theme::R_SM))
    .on_press(Message::ToggleBlock(cx.session, b.id));
    let quote = row![
        container(Space::new())
            .width(2)
            .height(Fill)
            .style(theme::flat(p.border_strong)),
        l.label(body, 13.0, p.muted).line_height(1.55).width(Fill),
    ]
    .spacing(12)
    .padding([0, 8])
    .height(iced::Length::Shrink);
    column![
        l.fx(head, Color::TRANSPARENT, p.hover, theme::R_SM),
        reveal(
            container(quote).padding(iced::Padding {
                top: 4.0,
                ..Default::default()
            }),
            open,
            l.reduce
        ),
    ]
    .into()
}

fn block<'a>(cx: Ctx<'a>, b: &'a BlockView) -> Element<'a, Message> {
    let l = cx.look;
    let p = l.pal;
    let (body, live, note) = match &b.state {
        BlockState::Open(o) => (o.text.as_str(), true, None),
        BlockState::Completed { content, partial } => {
            let (s, cut) = content_text(content);
            let note = match (cut, *partial) {
                (true, _) => Some("preview; full text is stored as a blob"),
                (false, true) => Some("cut short"),
                (false, false) => None,
            };
            (s, false, note)
        }
        BlockState::Aborted { reason } => {
            return l
                .label(
                    format!("Block ended without content ({reason})"),
                    12.0,
                    p.faint,
                )
                .into();
        }
        _ => return l.label("Block in an unknown state", 12.0, p.faint).into(),
    };
    let mut col = column![].spacing(6);
    col = col.push(match b.kind {
        BlockKind::Thinking => thinking(cx, b, body, live),
        _ => rich(l, body, 14.0, p.text),
    });
    if live {
        col = col.push(l.status_dot(p.accent, 6.0, true));
    }
    if let Some(note) = note {
        col = col.push(l.label(note, 11.5, p.faint));
    }
    col.into()
}

fn tool<'a>(l: Look, t: &'a ToolCallView) -> Element<'a, Message> {
    let p = l.pal;
    let (color, pulse, detail) = match &t.state {
        ToolCallState::Requested if t.approval.as_ref().is_some_and(|a| a.is_pending()) => {
            (p.amber, true, "awaiting approval".to_owned())
        }
        ToolCallState::Requested => (p.faint, false, "requested".to_owned()),
        ToolCallState::Running { .. } => (p.accent, true, "running".to_owned()),
        ToolCallState::Completed(r) => {
            let ok = r.status == ToolStatus::Ok;
            let text = if r.summary.is_empty() {
                r.status.to_string()
            } else {
                r.summary.clone()
            };
            (if ok { p.green } else { p.red }, false, text)
        }
        _ => (p.faint, false, "unknown state".to_owned()),
    };
    let (args, _) = content_text(&t.args);
    let args: String = args.chars().take(120).collect();
    row![
        container(l.status_dot(color, 6.0, pulse))
            .width(12)
            .center_x(12),
        icon(Icon::Terminal, 13.0, p.muted),
        l.mono(t.tool.as_str(), 12.5, p.text),
        container(
            iced::widget::text(args)
                .font(MONO)
                .size(l.code(12.0))
                .color(p.faint)
                .wrapping(iced::widget::text::Wrapping::None)
        )
        .width(Fill)
        .clip(true),
        l.label(detail, 12.0, p.muted),
    ]
    .spacing(8)
    .align_y(Center)
    .into()
}

fn ending<'a>(l: Look, turn: &'a TurnView) -> Option<Element<'a, Message>> {
    let p = l.pal;
    let TurnState::Finished(f) = &turn.state else {
        return None;
    };
    if f.outcome == TurnOutcome::Completed {
        let secs = f.active_ms / 1000;
        return Some(
            l.label(format!("{} · {secs}s", turn.model), 11.5, p.faint)
                .into(),
        );
    }
    let outcome = f.outcome.to_string();
    let mut text = match &f.message {
        Some(m) => format!("{outcome}: {m}"),
        None => outcome,
    };
    if let Some(class) = f.failure_class {
        text.push_str(&format!(" ({class})"));
    }
    Some(
        row![
            icon(Icon::Square, 12.0, p.muted),
            l.label(text, 12.5, p.muted).font(MEDIUM)
        ]
        .spacing(6)
        .align_y(Center)
        .into(),
    )
}

/// One turn: its rows in commit order, then how it ended.
pub(super) fn turn<'a>(cx: Ctx<'a>, turn: &'a TurnView) -> Element<'a, Message> {
    let l = cx.look;
    let mut col = column![].spacing(12).width(Fill);
    for entry in &turn.entries {
        col = col.push(match entry {
            TranscriptEntry::User(m) => user(l, m),
            TranscriptEntry::Block(b) => block(cx, b),
            TranscriptEntry::Tool(t) => tool(l, t),
            _ => l
                .label("Unsupported transcript row", 12.0, l.pal.faint)
                .into(),
        });
    }
    if let Some(end) = ending(l, turn) {
        col = col.push(end);
    }
    col.into()
}
