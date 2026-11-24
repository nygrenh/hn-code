//! The queue pane body: conflict banner, lanes and the selected row's actions.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::SessionId;
use client_state::view::{
    ConflictResolution, Delivery, ItemState, OutboxState, Q, QueueMove, QueueView,
};
use iced::widget::tooltip::Position::Bottom;
use iced::widget::{Space, button, column, container, keyed_column, row, scrollable, text_editor};
use iced::{Center, Color, Element, Fill};

use crate::app::{App, Message};
use crate::icons::{Icon, icon};
use crate::theme::{self, Pal};
use crate::ui::{Look, MEDIUM};

use super::edit::EDITOR_ID;
use super::{Editing, LaneRows, Load, QueueMsg, QueueUi, Row, Shown, Target, conflicts, lanes};

/// Marks a row whose change is held in memory only.
const UNSAVED: &str = "not saved";
const UNSAVED_TIP: &str = "Held in memory only: lost if Tau exits before the master confirms it";

fn msg(m: QueueMsg) -> Message {
    Message::Queue(m)
}

fn empty<'a>(l: Look, text: &'a str) -> Element<'a, Message> {
    container(l.label(text, 13.0, l.pal.faint))
        .center(Fill)
        .into()
}

/// A small text button; disabled without a message.
fn text_btn<'a>(
    l: Look,
    label: &'a str,
    color: Color,
    on: Option<Message>,
) -> Element<'a, Message> {
    button(l.label(label, 12.0, color))
        .padding([2, 8])
        .style(theme::outline(l.pal))
        .on_press_maybe(on)
        .into()
}

/// The pane body for the selected session.
pub(crate) fn view<'a>(app: &'a App, l: Look) -> Element<'a, Message> {
    let Some(session) = app.active else {
        return empty(l, "Select a session to see its queue.");
    };
    if app.sink.is_none() {
        return empty(l, "The queue is shown while the client runs.");
    }
    let Some(view) = app.model.queue(session).filter(|v| v.loaded) else {
        return empty(l, "Loading the queue…");
    };
    let mut body = column![].spacing(12).padding(10);
    if let Some(banner) = banner(app, l, view) {
        body = body.push(banner);
    }
    let shown = lanes(view);
    if shown.is_empty() {
        body = body.push(l.label("Nothing queued.", 13.0, l.pal.faint));
    }
    for lane in shown {
        body = body.push(lane_view(app, l, session, lane));
    }
    scrollable(body)
        .style(theme::scrollbar(l.pal))
        .height(Fill)
        .into()
}

/// Held changes with Rebase and Discard.
fn banner<'a>(app: &'a App, l: Look, view: &'a QueueView) -> Option<Element<'a, Message>> {
    let p = l.pal;
    let held = conflicts(view);
    if held.is_empty() {
        return None;
    }
    let master = view.session.master();
    let mut rows = column![
        row![
            icon(Icon::Alert, 13.0, p.amber),
            l.label("A newer edit changed these items", 12.5, p.amber)
                .font(MEDIUM),
        ]
        .spacing(6)
        .align_y(Center)
    ]
    .spacing(6);
    for c in held {
        let busy = app.queue.resolving.contains(&c.intent);
        let resolve = |resolution| {
            (!busy).then_some(msg(QueueMsg::Resolve {
                master,
                intent: c.intent,
                resolution,
            }))
        };
        let reason = app.queue.reason(c.intent).unwrap_or("stale revision");
        rows = rows.push(
            row![
                column![
                    l.label(one_line(c.preview), 12.5, p.text),
                    l.label(reason, 11.5, p.muted),
                ]
                .spacing(2)
                .width(Fill),
                text_btn(l, "Rebase", p.text, resolve(ConflictResolution::Rebase)),
                text_btn(l, "Discard", p.muted, resolve(ConflictResolution::Discard)),
            ]
            .spacing(6)
            .align_y(Center),
        );
    }
    Some(
        container(rows)
            .padding([8, 10])
            .width(Fill)
            .style(theme::bordered(p, theme::alpha(p.amber, 0.12), theme::R_MD))
            .into(),
    )
}

fn lane_view<'a>(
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
        Shown::Item(state) => state.to_string(),
        Shown::Sending(OutboxState::Conflict) => "conflict".into(),
        Shown::Sending(_) => "sending".into(),
    }
}

fn state_color(p: Pal, shown: Shown) -> Color {
    match shown {
        Shown::Item(ItemState::Running | ItemState::Stopping) => p.accent,
        Shown::Item(ItemState::Failed | ItemState::Interrupted) => p.red,
        Shown::Item(ItemState::Queued) | Shown::Sending(OutboxState::Pending) => p.text,
        Shown::Sending(OutboxState::Conflict) => p.amber,
        _ => p.faint,
    }
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn row_view<'a>(app: &'a App, l: Look, session: Q<SessionId>, r: Row<'a>) -> Element<'a, Message> {
    let p = l.pal;
    let ui = &app.queue;
    let selected = r.item.is_some() && r.item == ui.selected;
    let mut line =
        row![container(l.mono(state_text(r.shown), 11.0, state_color(p, r.shown))).width(78),]
            .spacing(8)
            .align_y(Center);
    if r.delivery == Some(Delivery::Steer) {
        line = line.push(
            container(l.label("steer", 10.5, p.accent))
                .padding([1, 6])
                .style(theme::pill(p.accent_soft(), 100.0)),
        );
    }
    line = line.push(l.label(one_line(r.preview), 12.5, p.text).width(Fill));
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
    let mut out = column![summary].spacing(4);
    if let (true, Some(item)) = (selected, r.item) {
        let t = Target {
            session,
            item: *item.id(),
            revision: r.revision,
        };
        match &ui.editing {
            Some(editing) if editing.target.item == t.item && editing.target.session == session => {
                out = out.push(editor(l, editing));
            }
            _ => out = out.push(actions(l, t, &r)),
        }
    }
    out.into()
}

fn actions<'a>(l: Look, t: Target, r: &Row<'_>) -> Element<'a, Message> {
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
            Some(Delivery::Steer) => ("Send as next turn", Delivery::NextTurn),
            _ => ("Steer running turn", Delivery::Steer),
        };
        bar = bar.push(text_btn(
            l,
            label,
            p.text,
            Some(msg(QueueMsg::Steer(t, to))),
        ));
    }
    if r.can_edit {
        bar = bar.push(text_btn(l, "Edit", p.text, Some(msg(QueueMsg::Edit(t)))));
    }
    if r.can_retry {
        bar = bar.push(text_btn(l, "Retry", p.text, Some(msg(QueueMsg::Retry(t)))));
    }
    if r.can_cancel {
        bar = bar.push(text_btn(l, "Cancel", p.red, Some(msg(QueueMsg::Cancel(t)))));
    }
    bar.into()
}

fn editor<'a>(l: Look, editing: &'a Editing) -> Element<'a, Message> {
    let p = l.pal;
    let mut input = text_editor(&editing.content).id(EDITOR_ID);
    if editing.ready() {
        input = input.on_action(|a| msg(QueueMsg::EditAction(a)));
    }
    let input = input
        .size(l.ui(13.0))
        .padding([6, 6])
        .min_height(60)
        .max_height(200)
        .style(theme::editor(p));
    let (hint, color) = match &editing.load {
        Load::Ready => ("Saving replaces the whole queued message.", p.faint),
        Load::Failed(why) => (why.as_str(), p.red),
        Load::Item(_) | Load::Blob(..) => ("Loading the whole message…", p.faint),
    };
    let save = editing.ready().then(|| msg(QueueMsg::SaveEdit));
    column![
        input,
        row![
            l.label(hint, 11.0, color),
            Space::new().width(Fill),
            text_btn(l, "Discard", p.muted, Some(msg(QueueMsg::DiscardEdit))),
            text_btn(l, "Save", p.text, save),
        ]
        .spacing(6)
        .align_y(Center),
    ]
    .spacing(6)
    .padding([0, 8])
    .into()
}
