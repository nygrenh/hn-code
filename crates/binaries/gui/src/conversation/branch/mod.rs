//! Branch navigation, regenerate and edit-and-resend: which turn each acts on,
//! and their controls.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::ui::Spacing;

use client_state::re_exports::TurnId;
use client_state::view::{
    ContentView, MessageOrigin, SessionView, TranscriptEntry, TurnState, TurnView,
};
use iced::widget::{Space, row};
use iced::{Center, Element};

use crate::app::Message;
use crate::icons::Icon;
use crate::projects::CatalogMsg;
use crate::ui::{Action, ActionKind, ActionState, MONO, Tip};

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
pub(super) fn nav<'a>(cx: TranscriptCtx<'a>, turn: &TurnView) -> Option<Element<'a, Message>> {
    let l = cx.look;
    let position = cx.view.branch_position(turn.id)?;
    if position.count < 2 {
        return None;
    }
    let step = |later: bool| {
        let target = switch_target(cx.view, turn.id, later);
        (cx.connected && target.is_some()).then_some(Message::Catalog(CatalogMsg::Branch {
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
            l.label(at, 11.5, l.pal.muted).font(MONO),
            Action::icon_only(
                Icon::ChevronRight,
                Tip::new("Next response"),
                ActionKind::Ghost,
                state(step(true), "No later response is available")
            )
            .view(l),
        ]
        .spacing(Spacing::Xs.pixels())
        .align_y(Center)
        .into(),
    )
}

/// The row under a turn: branch navigation and, on the last turn, Regenerate.
pub(super) fn footer<'a>(cx: TranscriptCtx<'a>, turn: &TurnView) -> Option<Element<'a, Message>> {
    let l = cx.look;
    let nav = nav(cx, turn);
    let last = cx.regenerate == Some(turn.id);
    if nav.is_none() && !last {
        return None;
    }
    let mut line = row![].spacing(Spacing::Md.pixels()).align_y(Center);
    if let Some(nav) = nav {
        line = line.push(nav);
    }
    if last {
        let on = cx
            .connected
            .then_some(Message::Catalog(CatalogMsg::Regenerate(
                cx.session, turn.id,
            )));
        line = line.push(
            Action::new(
                "Regenerate",
                ActionKind::Secondary,
                state(on, "Connect hn-code to regenerate this response"),
            )
            .icon(Icon::Refresh)
            .view(l),
        );
    }
    Some(line.push(Space::new()).into())
}

/// The Edit button of a turn's opening message.
pub(super) fn edit_button<'a>(cx: TranscriptCtx<'a>, turn: TurnId) -> Element<'a, Message> {
    let on = cx
        .connected
        .then_some(Message::Catalog(CatalogMsg::EditStart(cx.session, turn)));
    Action::new(
        "Edit",
        ActionKind::Ghost,
        state(on, "Connect hn-code to edit and resend"),
    )
    .view(cx.look)
}
