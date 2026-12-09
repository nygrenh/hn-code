//! Lane rows and the selected row's actions.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::SessionId;
use client_state::view::{Delivery, ItemState, OutboxState, Q, QueueMove};
use iced::widget::tooltip::Position::Bottom;
use iced::widget::{Space, button, column, container, keyed_column, row};
use iced::{Center, Color, Element, Fill};

use crate::app::{App, Message};
use crate::errors::human_turn_failure;
use crate::icons::Icon;
use crate::theme::{self, Pal};
use crate::ui::{Look, MEDIUM};

use super::super::detail::editor;
use super::super::edit::EDIT_UNAVAILABLE;
use super::super::{LaneRows, QueueMsg, Row, Shown, Target};
use super::{msg, text_btn};

/// Marks a row whose change is held in memory only.
const UNSAVED: &str = "not saved";
const UNSAVED_TIP: &str =
    "Held in memory only: lost if hn-code exits before the master confirms it";

pub(super) fn lane_view<'a>(
    app: &'a App,
    l: Look,
    session: Q<SessionId>,
    lane: LaneRows<'a>,
) -> Element<'a, Message> {
    let p = l.pal;
    let title = l.label(lane.title(), 11.5, p.muted).font(MEDIUM);
    let rows = keyed_column(
        lane.rows
            .into_iter()
            .map(|r| (r.key, row_view(app, l, session, r))),
    )
    .spacing(2);
    column![title, rows].spacing(4).into()
}

fn state_text(shown: Shown) -> String {
    match shown {
        Shown::Item(state) => {
            client_present::item_state(state).headline(client_present::Case::Lower)
        }
        Shown::Sending(state) => {
            client_present::outbox_state(state).headline(client_present::Case::Lower)
        }
    }
}

fn state_color(p: Pal, shown: Shown) -> Color {
    match shown {
        Shown::Item(ItemState::Running | ItemState::Stopping) => p.accent,
        Shown::Item(ItemState::Failed | ItemState::Interrupted) => p.red,
        Shown::Item(ItemState::Queued) | Shown::Sending(OutboxState::Pending) => p.text,
        Shown::Sending(OutboxState::Conflict) => p.amber,
        Shown::Item(
            ItemState::Succeeded
            | ItemState::Stopped
            | ItemState::Cancelled
            | ItemState::Delivered
            | ItemState::Unknown(_),
        )
        | Shown::Sending(OutboxState::Sent | OutboxState::Uncertain) => p.faint,
    }
}

fn row_view<'a>(app: &'a App, l: Look, session: Q<SessionId>, r: Row<'a>) -> Element<'a, Message> {
    let p = l.pal;
    let ui = &app.queue;
    let selected = r.item.is_some() && r.item == ui.selected;
    let state = container(l.mono(state_text(r.shown), 11.0, state_color(p, r.shown))).width(78);
    let state = match r.failure {
        Some(class) => l.tip(state, human_turn_failure(class), None, Bottom),
        None => state.into(),
    };
    let mut line = row![state].spacing(8).align_y(Center);
    if r.delivery == Some(Delivery::Steer) {
        line = line.push(
            container(l.label(
                client_present::delivery(Delivery::Steer).headline(client_present::Case::Lower),
                10.5,
                p.accent,
            ))
            .padding([1, 6])
            .style(theme::pill(p.accent_soft(), 100.0)),
        );
    }
    line = line.push(l.label(r.preview.clone(), 12.5, p.text).width(Fill));
    if r.unsaved(&app.model.unsaved) {
        let mark = l.label(UNSAVED, 11.0, p.amber);
        line = line.push(l.tip(mark, UNSAVED_TIP, None, Bottom));
    } else if !r.settled && r.item.is_some() {
        line = line.push(l.label("saving…", 11.0, p.faint));
    }
    let mut summary = button(line)
        .width(Fill)
        .padding([5, 8])
        .style(theme::nav(p, selected));
    if let Some(item) = r.item {
        summary = summary.on_press(msg(QueueMsg::Select(item)));
    }
    let ordinary_input = app.layers.inline().is_none();
    let mut out = column![crate::app::layers::gate(summary.into(), ordinary_input)].spacing(4);
    if let (true, Some(item)) = (selected, r.item) {
        let t = Target {
            session,
            item: *item.id(),
            revision: r.revision,
        };
        let pending = app
            .model
            .pending_for(client_state::view::Target::Queue(item));
        match (app.layers.queue_edit(), pending) {
            (Some(editing), _)
                if editing.target.item == t.item && editing.target.session == session =>
            {
                out = out.push(editor(l, editing));
            }
            (_, Some(pending)) => {
                let text = match &pending.state {
                    client_state::view::PendingState::InFlight => "Saving…",
                    client_state::view::PendingState::Queued => "Waiting to send",
                    client_state::view::PendingState::Uncertain => "Waiting for confirmation",
                    client_state::view::PendingState::Conflict(_) => {
                        "Resolve the conflict to continue"
                    }
                };
                out = out.push(l.label(text, 11.5, p.muted));
            }
            (_, None) => {
                out = out.push(crate::app::layers::gate(
                    actions(l, t, &r, app.edit_chunk(session).is_some()),
                    ordinary_input,
                ))
            }
        }
    }
    out.into()
}

fn actions<'a>(l: Look, t: Target, r: &Row<'_>, can_read: bool) -> Element<'a, Message> {
    let p = l.pal;
    let mut bar = row![Space::new().width(78)].spacing(4).align_y(Center);
    if let Some(anchor) = r.up {
        let up = l.icon_btn(
            Icon::ArrowUp,
            12.0,
            false,
            msg(QueueMsg::Move(t, QueueMove::Before(anchor))),
        );
        bar = bar.push(l.tip(up, "Move up", None, Bottom));
    }
    if let Some(anchor) = r.down {
        let down = l.icon_btn(
            Icon::ArrowDown,
            12.0,
            false,
            msg(QueueMsg::Move(t, QueueMove::After(anchor))),
        );
        bar = bar.push(l.tip(down, "Move down", None, Bottom));
    }
    if r.can_steer {
        let (label, to) = match r.delivery {
            Some(Delivery::Steer) => ("Send after the response", Delivery::NextTurn),
            Some(Delivery::NextTurn) | None => ("Send during the response", Delivery::Steer),
        };
        bar = bar.push(text_btn(
            l,
            label,
            p.text,
            Some(msg(QueueMsg::Steer(t, to))),
        ));
    }
    if r.can_edit && can_read {
        bar = bar.push(text_btn(l, "Edit", p.text, Some(msg(QueueMsg::Edit(t)))));
    } else if r.can_edit {
        let edit = text_btn(l, "Edit", p.faint, None);
        bar = bar.push(l.tip(edit, EDIT_UNAVAILABLE, None, Bottom));
    }
    if r.can_retry {
        bar = bar.push(text_btn(l, "Retry", p.text, Some(msg(QueueMsg::Retry(t)))));
    }
    if r.can_cancel {
        bar = bar.push(text_btn(l, "Cancel", p.red, Some(msg(QueueMsg::Cancel(t)))));
    }
    bar.into()
}
