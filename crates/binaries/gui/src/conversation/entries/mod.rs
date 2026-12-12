//! Transcript rows: user messages, text and thinking blocks, tool calls and turn endings.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::ui::Spacing;

use std::collections::HashSet;

use client_state::re_exports::{SessionId, TurnId};
use client_state::view::{
    BlockKind, BlockState, BlockView, ContentView, MessageOrigin, Q, SessionView, TranscriptEntry,
    TurnView, UserMessageView,
};
use iced::widget::text::{LineHeight, Span};
use iced::widget::{column, container, keyed_column, rich_text, row, span};
use iced::{Color, Element, Fill, Font, border};

use crate::app::{Layer, Message, layers::gate};
use crate::icons::{Icon, icon};
use crate::projects::{CatalogMsg, EditDraft};
use crate::theme;
use crate::ui::{
    Action, ActionBar, ActionKind, ActionState, Ctx, Editor, EditorHeight, EditorState, Line,
    MEDIUM, MONO, SEMIBOLD, Submit,
};

use super::branch;
use super::inline::{Mark, runs};
use super::keys::{RowId, RowKey, row_id};
use super::tool;

/// What the rows need besides the turn.
#[derive(Clone, Copy, Debug)]
pub(super) struct TranscriptCtx<'a> {
    pub(super) look: Ctx,
    pub(super) session: Q<SessionId>,
    /// Expanded rows.
    pub(super) toggled: &'a HashSet<RowKey>,
    /// Approval answers and card editors.
    pub(super) layers: &'a crate::app::LayerStack,
    pub(super) model: &'a crate::model::Model,
    /// Whether intents reach a runtime.
    pub(super) connected: bool,
    /// The session's transcript, for branch positions.
    pub(super) view: &'a SessionView,
    pub(super) work: Option<client_state::view::WorkStatus>,
    /// The turn Regenerate acts on.
    pub(super) regenerate: Option<TurnId>,
    /// A message being edited for resend.
    pub(super) edit: Option<&'a EditDraft>,
}

fn rich<'a>(l: Ctx, s: &'a str, size: f32, color: Color) -> Element<'a, Message> {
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
                .padding([Spacing::Xs.pixels(), Spacing::Sm.pixels()]),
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

fn editor<'a>(l: Ctx, edit: &'a EditDraft) -> Element<'a, Message> {
    let p = l.pal;
    let save = Message::Catalog(CatalogMsg::EditSubmit);
    let input = Editor::new(
        l,
        &edit.content,
        EditorState::Editable(Box::new(|action| {
            Message::Catalog(CatalogMsg::EditAction(action))
        })),
    )
    .id(super::EDIT_ID)
    .height(EditorHeight::Panel)
    .submit(Submit::CtrlEnter, save.clone());
    let buttons = ActionBar::new(
        l,
        Line::new(l, "Starts an alternate response"),
        [
            Action::new(
                "Save & resend",
                ActionKind::Primary,
                ActionState::Enabled(save),
            ),
            Action::new(
                "Cancel",
                ActionKind::Secondary,
                ActionState::Enabled(Message::Catalog(CatalogMsg::EditCancel)),
            ),
        ],
    );
    container(column![input, buttons].spacing(Spacing::Md.pixels()))
        .padding([Spacing::Md.pixels(), Spacing::Lg.pixels()])
        .width(Fill)
        .style(theme::card(p, 12.0))
        .into()
}

fn user<'a>(cx: TranscriptCtx<'a>, turn: TurnId, m: &'a UserMessageView) -> Element<'a, Message> {
    let l = cx.look;
    let p = l.pal;
    let opening = m.origin == MessageOrigin::TurnStart;
    if opening
        && let Some(edit) = cx
            .edit
            .filter(|e| e.session == cx.session && e.turn == turn)
    {
        return cx.layers.inline_widget(editor(l, edit));
    }
    let (body, cut) = content_text(&m.content);
    let mut col = column![rich(l, body, 14.0, p.text)].spacing(Spacing::Sm.pixels());
    if cut {
        col = col.push(l.label("Showing a preview of the message", 11.5, p.faint));
    }
    for a in &m.attachments {
        col = col.push(
            row![
                icon(Icon::Paperclip, 12.0, p.muted),
                l.mono(a.name.as_str(), 11.5, p.muted)
            ]
            .spacing(Spacing::Sm.pixels()),
        );
    }
    let copy = super::copy_action(if cut { "Copy preview" } else { "Copy" }, body).map(|action| {
        action.id(format!(
            "copy-message:{}:{}:{}",
            cx.session.master(),
            cx.session.id(),
            m.message_id
        ))
    });
    let controls = copy
        .into_iter()
        .chain(opening.then(|| branch::edit_action(cx, turn)));
    col = col.push(ActionBar::new(l, Line::new(l, ""), controls));
    container(col)
        .padding([Spacing::Md.pixels(), Spacing::Lg.pixels()])
        .width(Fill)
        .style(theme::card(p, 12.0))
        .into()
}

fn thinking<'a>(
    cx: TranscriptCtx<'a>,
    b: &'a BlockView,
    body: &'a str,
    live: bool,
) -> Element<'a, Message> {
    let l = cx.look;
    let p = l.pal;
    let key = RowKey {
        session: cx.session,
        row: RowId::Block(b.id),
    };
    let open = cx.toggled.contains(&key);
    let title = if live { "Thinking…" } else { "Thought" };
    column![
        l.label(title, 13.0, p.muted),
        crate::ui::Block::new(
            l,
            body.to_owned(),
            open,
            Message::ToggleRow(key),
            Message::CopyText(body.to_owned())
        ),
    ]
    .spacing(Spacing::Xs.pixels())
    .into()
}

fn block<'a>(cx: TranscriptCtx<'a>, b: &'a BlockView) -> Element<'a, Message> {
    let l = cx.look;
    let p = l.pal;
    let (body, live, preview, note) = match &b.state {
        BlockState::Open(o) => (o.text.as_str(), true, false, None),
        BlockState::Completed { content, partial } => {
            let (s, cut) = content_text(content);
            let note = match (cut, *partial) {
                (true, _) => Some("Showing a preview of the response"),
                (false, true) => Some("cut short"),
                (false, false) => None,
            };
            (s, false, cut, note)
        }
        BlockState::Aborted { reason } => {
            return l
                .label(
                    client_present::block_abort_reason(*reason)
                        .headline
                        .into_owned(),
                    12.0,
                    p.faint,
                )
                .into();
        }
    };
    let mut col = column![].spacing(Spacing::Sm.pixels());
    col = col.push(match b.kind {
        BlockKind::Thinking => thinking(cx, b, body, live),
        BlockKind::Text | BlockKind::Unknown(_) => {
            let copy = super::copy_action(if preview { "Copy preview" } else { "Copy" }, body);
            column![
                rich(l, body, 14.0, p.text),
                copy.map(|action| action.view(l)),
            ]
            .into()
        }
    });
    if live {
        col = col.push(l.status_dot(p.accent, 6.0, true));
    }
    if let Some(note) = note {
        col = col.push(l.label(note, 11.5, p.faint));
    }
    col.into()
}

/// One turn: its rows in commit order, keyed by their ids, then how it ended.
pub(super) fn turn<'a>(cx: TranscriptCtx<'a>, turn: &'a TurnView) -> Element<'a, Message> {
    let l = cx.look;
    let key = |row| RowKey {
        session: cx.session,
        row,
    };
    let mut rows: Vec<(RowKey, Element<'a, Message>)> = Vec::new();
    for entry in &turn.entries {
        let element = match entry {
            TranscriptEntry::User(m) => user(cx, turn.id, m),
            TranscriptEntry::Block(b) => block(cx, b),
            TranscriptEntry::Tool(t) => tool::view(cx, t),
        };
        if let Some(id) = row_id(entry) {
            let active = match (cx.layers.inline(), entry) {
                (None, _) => true,
                (Some(Layer::Resend(edit)), TranscriptEntry::User(user)) => {
                    edit.session == cx.session
                        && edit.turn == turn.id
                        && user.origin == MessageOrigin::TurnStart
                }
                (Some(Layer::ApprovalEditor(edit)), TranscriptEntry::Tool(tool)) => tool
                    .approval
                    .as_ref()
                    .is_some_and(|approval| (cx.session, approval.id) == edit.0),
                (Some(_), _) => false,
            };
            let owned = crate::app::layers::item_gate(
                gate(element, active),
                format!(
                    "transcript:{}:{}:{id:?}",
                    cx.session.master(),
                    cx.session.id()
                ),
            );
            rows.push((key(id), owned));
        }
    }
    let live = cx.work.filter(|status| status.turn == turn.id);
    if let Some(status) = live {
        rows.push((
            key(RowId::Ending(turn.id)),
            super::ending::working(l, status),
        ));
    } else if let Some(end) = super::ending::ending(l, cx.session.master(), turn) {
        rows.push((
            key(RowId::Ending(turn.id)),
            gate(end, cx.layers.inline().is_none()),
        ));
    }
    if let Some(footer) = branch::footer(cx, turn) {
        rows.push((
            key(RowId::Branch(turn.id)),
            gate(footer, cx.layers.inline().is_none()),
        ));
    }
    keyed_column(rows)
        .spacing(Spacing::Md.pixels())
        .width(Fill)
        .into()
}
