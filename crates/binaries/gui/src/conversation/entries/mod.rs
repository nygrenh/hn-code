//! Transcript rows: user messages, text and thinking blocks, tool calls and turn endings.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::{HAIRLINE, Radius};

use crate::theme::IconSize;

use crate::theme::{Control, Type};

use crate::ui::Spacing;

use std::collections::HashSet;
use std::sync::Arc;

use client_state::re_exports::{SessionId, TurnId};
use client_state::view::{
    BlockKind, BlockState, BlockView, BranchPosition, MessageOrigin, Q, ToolCallView,
    TranscriptEntry, TurnView, UserMessageView,
};
use iced::widget::{Space, column, container, row};
use iced::{Element, Fill, Length};

use crate::app::{Layer, Message, layers::gate};
use crate::icons::{Icon, icon};
use crate::projects::{CatalogMsg, EditDraft};
use crate::theme;
use crate::ui::{
    Action, ActionBar, ActionKind, ActionState, BubbleAction, Ctx, Editor, EditorHeight,
    EditorState, Line, Reveal, Slot, Submit, Thought, bubble, keyed_column, markdown_document,
    markdown_parsed,
};

use super::branch;
use super::keys::{RowId, RowKey, row_id};
use super::prepared::{PreparedSession, PreparedTurn, Spot, TextKey, content_text};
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
    pub(super) approvals: &'a crate::approvals::ApprovalsUi,
    /// The pages of open scripts.
    pub(super) scripts: &'a super::script::ScriptsUi,
    pub(super) model: &'a crate::model::Model,
    /// Whether intents reach a runtime.
    pub(super) connected: bool,
    /// Its texts, parsed ahead.
    pub(super) prepared: Option<&'a PreparedSession>,
    pub(super) work: Option<client_state::view::WorkStatus>,
    /// The turn Regenerate acts on.
    pub(super) regenerate: Option<TurnId>,
    /// What plan lines need.
    pub(super) plans: crate::plans::PlanCx<'a>,
    pub(super) summaries: &'a crate::summaries::SummariesUi,
    /// A message being edited for resend.
    pub(super) edit: Option<&'a EditDraft>,
}

/// The text `key` names, borrowed when prepared and else parsed here from `source`.
fn prose<'a>(
    l: Ctx,
    prepared: Option<&'a PreparedTurn>,
    (key, source): (TextKey, &str),
    id: &str,
    width: Length,
) -> Element<'a, Message> {
    let (size, color) = (Type::Prose, l.pal.text);
    match prepared.and_then(|turn| turn.text(key)) {
        Some(text) => markdown_document(l, &text.doc, id, size, color, width),
        None => {
            crate::perf::count(|c| c.prepared_misses += 1);
            tracing::debug!(?key, "transcript text was not prepared");
            markdown_parsed(l, source, id, size, color, width)
        }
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
    let failure = edit
        .failure
        .as_deref()
        .map(|text| l.label(text, Type::Caption, p.red));
    container(column![input, failure, buttons].spacing(l.space(Spacing::Md)))
        .padding([l.space(Spacing::Md), l.space(Spacing::Lg)])
        .width(Fill)
        .style(theme::card(p, 12.0))
        .into()
}

fn user<'a>(
    cx: TranscriptCtx<'a>,
    turn: TurnId,
    prepared: Option<&'a PreparedTurn>,
    m: &'a UserMessageView,
) -> Element<'a, Message> {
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
    let key = format!("{}:{}", cx.session.id(), m.message_id);
    let text = TextKey::Message(m.message_id);
    let mut col = column![prose(l, prepared, (text, body), &key, Length::Shrink)]
        .spacing(l.space(Spacing::Sm));
    if cut {
        col = col.push(l.label("Showing a preview of the message", Type::Caption, p.muted));
    }
    for a in &m.attachments {
        col = col.push(
            row![
                icon(Icon::Paperclip, l.icon_size(IconSize::Xs), p.muted),
                l.mono(a.name.as_str(), Type::Caption, p.muted)
            ]
            .spacing(l.space(Spacing::Sm)),
        );
    }
    let copy = (!body.is_empty()).then(|| BubbleAction {
        icon: Icon::Copy,
        tip: client_present::copy_message(cut),
        state: ActionState::Enabled(Message::CopyText(
            prepared
                .and_then(|turn| turn.text(text))
                .and_then(|text| text.copy.clone())
                .unwrap_or_else(|| Arc::from(body)),
        )),
        id: Some(format!(
            "copy-message:{}:{}:{}",
            cx.session.master(),
            cx.session.id(),
            m.message_id
        )),
    });
    let controls = copy
        .into_iter()
        .chain(opening.then(|| branch::edit_action(cx, turn)));
    bubble(l, col, controls)
}

fn thinking<'a>(cx: TranscriptCtx<'a>, b: &'a BlockView, body: &'a str) -> Element<'a, Message> {
    let key = RowKey {
        session: cx.session,
        row: RowId::Block(b.id),
    };
    Thought::new(body, cx.toggled.contains(&key), Message::ToggleRow(key)).view(cx.look)
}

fn block<'a>(
    cx: TranscriptCtx<'a>,
    prepared: Option<&'a PreparedTurn>,
    b: &'a BlockView,
) -> Element<'a, Message> {
    let l = cx.look;
    let p = l.pal;
    let (body, note) = match &b.state {
        BlockState::Open(o) => (o.text.as_str(), None),
        BlockState::Completed { content, partial } => {
            let (s, cut) = content_text(content);
            let note = match (cut, *partial) {
                (true, _) => Some("Showing a preview of the response"),
                (false, true) => Some("cut short"),
                (false, false) => None,
            };
            (s, note)
        }
        BlockState::Aborted { reason } => {
            return l
                .label(
                    client_present::block_abort_reason(*reason)
                        .headline
                        .into_owned(),
                    Type::Small,
                    p.faint,
                )
                .into();
        }
    };
    let mut col = column![].spacing(l.space(Spacing::Sm));
    col = col.push(match b.kind {
        BlockKind::Thinking => thinking(cx, b, body),
        BlockKind::Text | BlockKind::Unknown(_) => {
            let key = format!("{}:{}", cx.session.id(), b.id);
            prose(l, prepared, (TextKey::Block(b.id), body), &key, Fill)
        }
    });
    if let Some(note) = note {
        col = col.push(l.label(note, Type::Caption, p.faint));
    }
    col.into()
}

/// Whether `entry` is an empty user message.
fn says_nothing(entry: &TranscriptEntry) -> bool {
    matches!(entry, TranscriptEntry::User(message)
        if message.attachments.is_empty() && content_text(&message.content).0.is_empty())
}

/// One turn: its rows in commit order, keyed by their ids, then how it ended.
pub(super) fn turn<'a>(
    cx: TranscriptCtx<'a>,
    turn: &'a TurnView,
    position: Option<BranchPosition>,
) -> Element<'a, Message> {
    let l = cx.look;
    let key = |row| RowKey {
        session: cx.session,
        row,
    };
    let mut rows: Vec<(RowKey, Element<'a, Message>)> = Vec::new();
    let prepared = cx.prepared.and_then(|session| session.turn(turn));
    let work = crate::plans::work(cx.plans, turn);
    let working = work.is_some();
    if let Some(work) = work {
        rows.push((
            key(RowId::Work(turn.id)),
            gate(work, cx.layers.inline().is_none()),
        ));
    }
    let summaries = crate::summaries::SummaryCx {
        plans: cx.plans,
        summaries: cx.summaries,
    };
    let marks = |spot| {
        crate::summaries::marks(summaries, turn, spot)
            .map(|(row, mark)| (key(row), gate(mark, cx.layers.inline().is_none())))
    };
    rows.extend(marks(Spot::Opening));
    for (index, entry) in turn.entries.iter().enumerate() {
        rows.extend(marks(Spot::Entry(index)));
        // Work on a plan may start without a note; the line above says what it is.
        if working && says_nothing(entry) {
            continue;
        }
        let element = match entry {
            TranscriptEntry::User(m) => user(cx, turn.id, prepared, m),
            TranscriptEntry::Block(b) => block(cx, prepared, b),
            TranscriptEntry::Tool(t) => tool::view(cx, prepared, turn, t),
        };
        if let Some(id) = row_id(entry) {
            let active = match (cx.layers.inline(), entry) {
                (None, _) => true,
                (Some(Layer::Resend(edit)), TranscriptEntry::User(user)) => {
                    edit.session == cx.session
                        && edit.turn == turn.id
                        && user.origin == MessageOrigin::TurnStart
                }
                (Some(Layer::ApprovalEditor(edit)), TranscriptEntry::Tool(tool)) => {
                    let asks = |call: &ToolCallView| {
                        let approval = call.approval.as_ref();
                        approval.is_some_and(|a| (cx.session, a.id) == edit.0)
                    };
                    asks(tool) || turn.children(tool.id).any(asks)
                }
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
    rows.extend(marks(Spot::Entry(turn.entries.len())));
    for (id, plan) in crate::plans::under_turn(cx.plans, turn) {
        rows.push((key(id), gate(plan, cx.layers.inline().is_none())));
    }
    let live = cx.work.filter(|status| status.turn == turn.id);
    if live.is_none()
        && let Some(changed) = super::changes::view(cx, turn)
    {
        rows.push((
            key(RowId::Changes(turn.id)),
            gate(changed, cx.layers.inline().is_none()),
        ));
    }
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
    if let Some(footer) = branch::footer(cx, turn, position) {
        rows.push((
            key(RowId::Branch(turn.id)),
            gate(footer, cx.layers.inline().is_none()),
        ));
    }
    let after: Vec<_> = marks(Spot::After).collect();
    crate::perf::count(|c| c.rows_built += (rows.len() + after.len()) as u64);
    let column = keyed_column(rows).spacing(l.space(Spacing::Sm)).width(Fill);
    let turn = match (live.is_none())
        .then(|| branch::actions(cx, turn))
        .flatten()
    {
        Some(actions) => Reveal::new(
            column,
            gate(actions, cx.layers.inline().is_none()),
            Slot::Corner {
                band: l.control(Control::Md),
            },
        )
        .into(),
        None => column.into(),
    };
    if after.is_empty() {
        return turn;
    }
    // Outside the turn, so that its hover actions stay at its own end.
    let after = keyed_column(after).spacing(l.space(Spacing::Sm));
    column![turn, after].spacing(l.space(Spacing::Xl)).into()
}
