//! Lane rows and the selected row's actions.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::Type;

use crate::ui::Spacing;

use client_state::re_exports::SessionId;
use client_state::view::{Delivery, ItemState, OutboxState, Q, QueueMove};
use iced::widget::{column, keyed_column};
use iced::{Color, Element};

use crate::app::{App, Message};
use crate::errors::human_turn_failure;
use crate::icons::Icon;
use crate::theme::Pal;
use crate::ui::{Action, ActionBar, ActionKind, ActionState, Ctx, Line, ListRow, MEDIUM};

use super::super::detail::editor;
use super::super::edit::EDIT_UNAVAILABLE;
use super::super::{QueueMsg, Row, Section, Shown, Target};
use super::msg;

const UNSAVED_TIP: &str =
    "Held in memory only: lost if hn-code exits before the master confirms it";

pub(super) fn section_view<'a>(
    app: &'a App,
    l: Ctx,
    session: Q<SessionId>,
    section: Section<'a>,
) -> Element<'a, Message> {
    let p = l.pal;
    let title = l
        .label(section.title(), Type::Caption, p.muted)
        .font(MEDIUM);
    let rows = keyed_column(
        section
            .rows
            .into_iter()
            .map(|r| (r.key, row_view(app, l, session, r))),
    )
    .spacing(l.space(Spacing::Xxs));
    column![title, rows].spacing(l.space(Spacing::Sm)).into()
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

fn row_view<'a>(app: &'a App, l: Ctx, session: Q<SessionId>, r: Row<'a>) -> Element<'a, Message> {
    let p = l.pal;
    let ui = &app.queue;
    let selected = r.item.is_some() && r.item == ui.selected;
    let mut meta = Vec::new();
    if let Some(class) = r.failure {
        meta.push(human_turn_failure(class));
    }
    if r.delivery == Some(Delivery::Steer) {
        meta.push(client_present::delivery(Delivery::Steer).headline(client_present::Case::Lower));
    }
    if r.unsaved(&app.model.unsaved) {
        meta.push(UNSAVED_TIP.into());
    } else if !r.settled && r.item.is_some() {
        meta.push("Saving…".into());
    }
    let row_action = r.item.map(|item| {
        Action::new(
            if selected { "Hide" } else { "Details" },
            ActionKind::Ghost,
            ActionState::Enabled(msg(QueueMsg::Select(item))),
        )
        .selected(selected)
    });
    let summary = ListRow::new(l, r.preview.clone(), row_action)
        .status(state_text(r.shown), state_color(p, r.shown))
        .meta(meta.join(" · "));
    let ordinary_input = app.layers.inline().is_none();
    let mut out = column![crate::app::layers::gate(summary.into(), ordinary_input)]
        .spacing(l.space(Spacing::Xxs));
    let has_actions = r.can_edit || r.can_cancel || r.can_retry || r.can_steer;
    if let (true, Some(item)) = (selected || has_actions, r.item) {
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
                out = out.push(app.layers.inline_widget(editor(l, editing)));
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
                out = out.push(l.label(text, Type::Caption, p.muted));
            }
            (_, None) => {
                out = out.push(crate::app::layers::gate(
                    actions(l, t, &r, app.edit_chunk(session).is_some()),
                    ordinary_input,
                ))
            }
        }
    }
    let owner = r
        .item
        .map_or_else(|| format!("{:?}", r.key), |item| item.id().to_string());
    crate::app::layers::item_gate(
        out.into(),
        format!("queue:{}:{}:{owner}", session.master(), session.id()),
    )
}

fn actions<'a>(ctx: Ctx, target: Target, record: &Row<'_>, can_read: bool) -> Element<'a, Message> {
    let enabled =
        |label, kind, message| Action::new(label, kind, ActionState::Enabled(msg(message)));
    let mut actions = Vec::new();
    if record.can_edit {
        let state = if can_read {
            ActionState::Enabled(msg(QueueMsg::Edit(target)))
        } else {
            ActionState::Disabled(client_present::Wording::label(EDIT_UNAVAILABLE))
        };
        actions.push(Action::new("Edit", ActionKind::Primary, state));
    }
    if record.can_retry {
        actions.push(enabled(
            "Retry",
            ActionKind::Primary,
            QueueMsg::Retry(target),
        ));
    }
    if record.can_cancel {
        actions.push(enabled(
            "Cancel",
            ActionKind::Danger,
            QueueMsg::Cancel(target),
        ));
    }
    if record.can_steer {
        let (label, delivery) = match record.delivery {
            Some(Delivery::Steer) => ("Send after the response", Delivery::NextTurn),
            Some(Delivery::NextTurn) | None => ("Send during the response", Delivery::Steer),
        };
        actions.push(enabled(
            label,
            ActionKind::Secondary,
            QueueMsg::Steer(target, delivery),
        ));
    }
    if let Some(anchor) = record.up {
        actions.push(
            enabled(
                "Move up",
                ActionKind::Ghost,
                QueueMsg::Move(target, QueueMove::Before(anchor)),
            )
            .icon(Icon::ArrowUp)
            .id(format!(
                "move-before:{}:{}:{anchor}",
                target.session.master(),
                target.item
            )),
        );
    }
    if let Some(anchor) = record.down {
        actions.push(
            enabled(
                "Move down",
                ActionKind::Ghost,
                QueueMsg::Move(target, QueueMove::After(anchor)),
            )
            .icon(Icon::ArrowDown)
            .id(format!(
                "move-after:{}:{}:{anchor}",
                target.session.master(),
                target.item
            )),
        );
    }
    ActionBar::new(ctx, Line::new(ctx, ""), actions).into()
}
