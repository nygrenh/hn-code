//! Branch navigation, regenerate and edit-and-resend: which turn each acts on,
//! and their controls.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::{Control, Type};

use crate::ui::Spacing;

use client_state::re_exports::TurnId;
use client_state::view::{
    BlockKind, BlockState, BranchPosition, ContentView, MessageOrigin, SessionView,
    TranscriptEntry, TurnState, TurnView,
};
use iced::widget::{Space, column, container, row};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::icons::Icon;
use crate::projects::CatalogMsg;
use crate::ui::{Action, ActionKind, ActionState, BubbleAction, MONO, Tip, TipPosition};

use super::entries::TranscriptCtx;

/// The leaf to make active when `turn` moves to its earlier or later
/// (`later`) sibling: that sibling's newest leaf. `None` at either end.
pub(crate) fn switch_target(view: &SessionView, turn: TurnId, later: bool) -> Option<TurnId> {
    let position = view.branch_position(turn)?;
    let index = if later {
        position
            .index
            .checked_add(1)
            .filter(|next| *next < position.count)?
    } else {
        position.index.checked_sub(1)?
    };
    let sibling = view.siblings(turn).get(index).map(|sibling| sibling.id)?;
    view.newest_leaf_from(sibling)
}

/// The last turn of the active branch, once it finished.
pub(crate) fn regenerate_target(view: &SessionView) -> Option<TurnId> {
    view.active_turns()
        .last()
        .filter(|turn| matches!(turn.state, TurnState::Finished(_)))
        .map(|turn| turn.id)
}

/// A turn's opening message; a message stored as a blob offers its preview.
pub(crate) fn opening_message(turn: &TurnView) -> Option<String> {
    turn.entries.iter().find_map(|entry| match entry {
        TranscriptEntry::User(m) if m.origin == MessageOrigin::TurnStart => {
            Some(match &m.content {
                ContentView::Inline(text) => text.clone(),
                ContentView::Blob { preview, .. } => preview.clone(),
            })
        }
        TranscriptEntry::User(_) | TranscriptEntry::Block(_) | TranscriptEntry::Tool(_) => None,
    })
}

fn state(on: Option<Message>, reason: &'static str) -> ActionState {
    on.map_or_else(
        || ActionState::Disabled(client_present::Wording::label(reason)),
        ActionState::Enabled,
    )
}

/// `‹ n/m ›` for a turn with siblings; `None` without a fork.
fn nav<'a>(
    cx: TranscriptCtx<'a>,
    turn: &TurnView,
    position: BranchPosition,
) -> Option<Element<'a, Message>> {
    let l = cx.look;
    if position.count < 2 {
        return None;
    }
    let step = |later: bool| {
        let open = if later {
            position.index.saturating_add(1) < position.count
        } else {
            position.index > 0
        };
        (cx.connected && open).then_some(Message::Catalog(CatalogMsg::Branch {
            session: cx.session,
            turn: turn.id,
            later,
        }))
    };
    let at = format!("{}/{}", position.index.saturating_add(1), position.count);
    Some(
        row![
            Action::icon_only(
                Icon::ChevronLeft,
                Tip::new("Previous response"),
                ActionKind::Ghost,
                state(step(false), "No previous response is available")
            )
            .view(l),
            l.label(at, Type::Caption, l.pal.muted).font(MONO),
            Action::icon_only(
                Icon::ChevronRight,
                Tip::new("Next response"),
                ActionKind::Ghost,
                state(step(true), "No later response is available")
            )
            .view(l),
        ]
        .spacing(l.space(Spacing::Xxs))
        .align_y(Center)
        .into(),
    )
}

/// Under a finished turn: branch navigation and what the turn cost.
///
/// Its last line is as tall as the icon row that [`actions`] floats over its end.
pub(super) fn footer<'a>(
    cx: TranscriptCtx<'a>,
    turn: &'a TurnView,
    position: Option<BranchPosition>,
) -> Option<Element<'a, Message>> {
    let l = cx.look;
    let nav = position.and_then(|position| nav(cx, turn, position));
    let total = cx
        .prepared
        .filter(|_| cx.plans.view.active_leaf == Some(turn.id))
        .and_then(|prepared| prepared.summaries().cost.as_deref());
    let (line, served) = super::ending::meta(l, turn, total)
        .map_or((None, None), |meta| (Some(meta.line), meta.served));
    if nav.is_none() && line.is_none() {
        return None;
    }
    let band = container(
        row![nav, line, Space::new().width(Fill)]
            .spacing(l.space(Spacing::Md))
            .align_y(Center),
    )
    .height(l.control(Control::Md))
    .center_y(l.control(Control::Md));
    Some(column![served, band].into())
}

/// A turn's reply as one text: its text blocks in order, and whether any is only a preview.
pub(crate) fn reply_text(turn: &TurnView) -> (String, bool) {
    let mut parts = Vec::new();
    let mut preview = false;
    for entry in &turn.entries {
        if let TranscriptEntry::Block(block) = entry
            && matches!(block.kind, BlockKind::Text | BlockKind::Unknown(_))
            && let BlockState::Completed { content, .. } = &block.state
        {
            let (text, cut) = match content {
                ContentView::Inline(text) => (text, false),
                ContentView::Blob { preview, .. } => (preview, true),
            };
            preview |= cut;
            parts.push(text.as_str());
        }
    }
    (parts.join("\n\n"), preview)
}

/// Copy and, on the last turn, Regenerate: icons that show on hover or focus.
pub(super) fn actions<'a>(cx: TranscriptCtx<'a>, turn: &TurnView) -> Option<Element<'a, Message>> {
    let l = cx.look;
    let (text, preview) = reply_text(turn);
    let copy = (!text.is_empty()).then(|| {
        Action::icon_only(
            Icon::Copy,
            Tip::new(client_present::copy_reply(preview)).position(TipPosition::Top),
            ActionKind::Ghost,
            ActionState::Enabled(Message::CopyText(text.into())),
        )
        .id(format!(
            "copy-reply:{}:{}:{}",
            cx.session.master(),
            cx.session.id(),
            turn.id
        ))
    });
    let regenerate = (cx.regenerate == Some(turn.id)).then(|| {
        let on = cx
            .connected
            .then_some(Message::Catalog(CatalogMsg::Regenerate(
                cx.session, turn.id,
            )));
        Action::icon_only(
            Icon::Refresh,
            Tip::new(client_present::regenerate()).position(TipPosition::Top),
            ActionKind::Ghost,
            state(on, "Connect hn-code to regenerate this response"),
        )
        .id(format!(
            "regenerate:{}:{}:{}",
            cx.session.master(),
            cx.session.id(),
            turn.id
        ))
    });
    let buttons: Vec<_> = copy.into_iter().chain(regenerate).collect();
    (!buttons.is_empty()).then(|| {
        row(buttons.into_iter().map(|button| button.view(l)))
            .spacing(l.space(Spacing::Xxs))
            .into()
    })
}

/// The Edit icon of a turn's opening message.
pub(super) fn edit_action(cx: TranscriptCtx<'_>, turn: TurnId) -> BubbleAction {
    let on = cx
        .connected
        .then_some(Message::Catalog(CatalogMsg::EditStart(cx.session, turn)));
    BubbleAction {
        icon: Icon::Pencil,
        tip: client_present::edit_message(),
        state: state(on, "Connect hn-code to edit and resend"),
        id: Some(format!(
            "edit-message:{}:{}:{turn}",
            cx.session.master(),
            cx.session.id()
        )),
    }
}
