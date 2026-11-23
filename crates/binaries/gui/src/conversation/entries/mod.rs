//! Transcript rows: user messages, text and thinking blocks, tool calls and turn endings.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::HashSet;

use client_state::re_exports::{SessionId, TurnId};
use client_state::view::{
    BlockKind, BlockState, BlockView, ContentView, MessageOrigin, Q, SessionView, TranscriptEntry,
    TurnOutcome, TurnState, TurnView, UserMessageView,
};
use iced::widget::text::{LineHeight, Span};
use iced::widget::{
    Space, button, column, container, keyed_column, rich_text, row, span, text_editor,
};
use iced::{Center, Color, Element, Fill, Font, border};

use crate::anim::{chevron, reveal};
use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::projects::{CatalogMsg, EditDraft};
use crate::theme;
use crate::ui::{Look, MEDIUM, MONO, SEMIBOLD};

use super::branch;
use super::inline::{Mark, runs};
use super::keys::{RowId, RowKey, row_id};
use super::tool;

/// What the rows need besides the turn.
#[derive(Clone, Copy, Debug)]
pub(super) struct Ctx<'a> {
    pub(super) look: Look,
    pub(super) session: Q<SessionId>,
    /// Expanded rows.
    pub(super) toggled: &'a HashSet<RowKey>,
    /// Approval answers and card editors.
    pub(super) approvals: &'a crate::approvals::Approvals,
    /// Whether intents reach a runtime.
    pub(super) connected: bool,
    /// The session's transcript, for branch positions.
    pub(super) view: &'a SessionView,
    /// The turn Regenerate acts on.
    pub(super) regenerate: Option<TurnId>,
    /// A message being edited for resend.
    pub(super) edit: Option<&'a EditDraft>,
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

fn editor<'a>(l: Look, edit: &'a EditDraft) -> Element<'a, Message> {
    let p = l.pal;
    let input = text_editor(&edit.content)
        .id(super::EDIT_ID)
        .on_action(|a| Message::Catalog(CatalogMsg::EditAction(a)))
        .size(l.ui(14.0))
        .line_height(1.5)
        .padding([6, 4])
        .min_height(48)
        .max_height(220)
        .style(theme::editor(p));
    let action = |label: &'a str, m: CatalogMsg| {
        button(l.label(label, 12.5, p.text))
            .padding([4, 10])
            .style(theme::outline(p))
            .on_press(Message::Catalog(m))
    };
    let buttons = row![
        l.label("Sends as a new branch", 11.5, p.faint),
        Space::new().width(Fill),
        action("Cancel", CatalogMsg::EditCancel),
        action("Save & resend", CatalogMsg::EditSubmit),
    ]
    .spacing(8)
    .align_y(Center);
    container(column![input, buttons].spacing(8))
        .padding([12, 16])
        .width(Fill)
        .style(theme::card(p, 12.0))
        .into()
}

fn user<'a>(cx: Ctx<'a>, turn: TurnId, m: &'a UserMessageView) -> Element<'a, Message> {
    let l = cx.look;
    let p = l.pal;
    let opening = m.origin == MessageOrigin::TurnStart;
    if opening
        && let Some(edit) = cx
            .edit
            .filter(|e| e.session == cx.session && e.turn == turn)
    {
        return editor(l, edit);
    }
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
    if opening {
        col = col.push(row![
            Space::new().width(Fill),
            branch::edit_button(cx, turn)
        ]);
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
    let key = RowKey {
        session: cx.session,
        row: RowId::Block(b.id),
    };
    let open = cx.toggled.contains(&key);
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
    .on_press(Message::ToggleRow(key));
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

/// One turn: its rows in commit order, keyed by their ids, then how it ended.
pub(super) fn turn<'a>(cx: Ctx<'a>, turn: &'a TurnView) -> Element<'a, Message> {
    let l = cx.look;
    let key = |row| RowKey {
        session: cx.session,
        row,
    };
    let mut rows: Vec<(RowKey, Element<'a, Message>)> = Vec::new();
    let mut unsupported = 0_usize;
    for entry in &turn.entries {
        let element = match entry {
            TranscriptEntry::User(m) => user(cx, turn.id, m),
            TranscriptEntry::Block(b) => block(cx, b),
            TranscriptEntry::Tool(t) => tool::view(cx, t),
            _ => {
                unsupported = unsupported.saturating_add(1);
                continue;
            }
        };
        if let Some(id) = row_id(entry) {
            rows.push((key(id), element));
        }
    }
    if unsupported > 0 {
        let note = l.label(
            format!("{unsupported} rows need a newer Tau"),
            12.0,
            l.pal.faint,
        );
        rows.push((key(RowId::Unsupported(turn.id)), note.into()));
    }
    if let Some(end) = ending(l, turn) {
        rows.push((key(RowId::Ending(turn.id)), end));
    }
    if let Some(footer) = branch::footer(cx, turn) {
        rows.push((key(RowId::Branch(turn.id)), footer));
    }
    keyed_column(rows).spacing(12).width(Fill).into()
}
