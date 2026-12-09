//! The masters pane: an overlay with the master list and the selected master.
use crate::prelude::*;

use client_state::view::MasterPhase;
use iced::widget::{
    Space, button, checkbox, column, container, mouse_area, row, scrollable, text, text_input,
};
use iced::{Center, Color, Element, Fill, mouse};

use crate::app::{App, Message};
use crate::icons::Icon;
use crate::model::phase_text;
use crate::theme::{self, Pal};
use crate::ui::{Look, MEDIUM, PANEL_RADIUS, SEMIBOLD, modal_shadow, shadowed};

use super::update::msg;
use super::{ConnMsg, Connections, MasterEntry, Status};

mod detail;
mod master;

const PANEL_W: f32 = 860.0;
const LIST_W: f32 = 300.0;

/// The dot colour of a phase and whether it pulses.
fn phase_tone(p: Pal, phase: MasterPhase) -> (Color, bool) {
    match phase {
        MasterPhase::Ready => (p.green, false),
        MasterPhase::Disconnected => (p.faint, false),
        MasterPhase::Revoked
        | MasterPhase::WrongMaster
        | MasterPhase::VersionMismatch { .. }
        | MasterPhase::PairingRequired => (p.red, false),
        MasterPhase::Connecting
        | MasterPhase::Handshaking
        | MasterPhase::Negotiating
        | MasterPhase::Pairing
        | MasterPhase::Backoff { .. } => (p.amber, true),
    }
}

/// A small outlined text button; disabled without `on`.
pub(super) fn action<'a>(l: Look, label: &'a str, on: Option<ConnMsg>) -> Element<'a, Message> {
    let p = l.pal;
    let color = if on.is_some() { p.text } else { p.faint };
    button(l.label(label, 12.0, color))
        .padding([3, 10])
        .style(theme::outline(p))
        .on_press_maybe(on.map(msg))
        .into()
}

/// Like [`action`], in the warning colour.
pub(super) fn danger<'a>(l: Look, label: &'a str, on: ConnMsg) -> Element<'a, Message> {
    let p = l.pal;
    button(l.label(label, 12.0, p.red))
        .padding([3, 10])
        .style(theme::outline(p))
        .on_press(msg(on))
        .into()
}

pub(super) fn heading<'a>(l: Look, name: &'a str) -> Element<'a, Message> {
    l.label(name, 10.5, l.pal.faint).font(SEMIBOLD).into()
}

fn status_line(l: Look, status: &Status) -> Element<'_, Message> {
    let p = l.pal;
    let color = if status.error { p.red } else { p.green };
    container(
        row![
            l.label(status.text.as_str(), 12.5, color),
            Space::new().width(Fill),
            l.icon_btn(Icon::X, 11.0, false, msg(ConnMsg::DismissStatus)),
        ]
        .align_y(Center),
    )
    .padding([4, 10])
    .style(theme::flat(theme::alpha(color, 0.12)))
    .into()
}

fn master_row<'a>(l: Look, c: &'a Connections, m: &'a MasterEntry) -> Element<'a, Message> {
    let p = l.pal;
    let selected = c.selected() == Some(m.id);
    let (color, pulse) = phase_tone(p, m.phase);
    let last = m.last_ready.map_or_else(
        || String::from("never connected"),
        |at| format!("connected {}", l.clock.when(at)),
    );
    let body = column![
        row![
            l.status_dot(color, 7.0, pulse),
            l.label(m.label.as_str(), 13.0, p.text).font(MEDIUM),
            Space::new().width(Fill),
            l.label(phase_text(m.phase), 11.0, p.faint),
        ]
        .spacing(8)
        .align_y(Center),
        l.label(last, 11.0, p.faint),
    ]
    .spacing(2);
    button(body)
        .width(Fill)
        .padding([6, 10])
        .style(theme::nav(p, selected))
        .on_press(msg(ConnMsg::Select(m.id)))
        .into()
}

fn list<'a>(l: Look, c: &'a Connections) -> Element<'a, Message> {
    let p = l.pal;
    let mut col = column![heading(l, "MASTERS")].spacing(4);
    if c.masters.is_empty() {
        col = col.push(l.label("No masters yet.", 12.5, p.muted));
    }
    for m in &c.masters {
        col = col.push(master_row(l, c, m));
    }
    let add = action(l, "Add master…", Some(ConnMsg::AddOpen));
    column![scrollable(col).height(Fill), add]
        .spacing(10)
        .width(LIST_W)
        .into()
}

fn right<'a>(l: Look, c: &'a Connections) -> Element<'a, Message> {
    let p = l.pal;
    match c.selected().and_then(|id| c.entry(id)) {
        Some(m) => master::detail(l, c, m),
        None => container(l.label("Select a master, or add one.", 13.0, p.faint))
            .center(Fill)
            .into(),
    }
}

/// The pane over a dimmed scrim; clicking the scrim closes it.
pub(crate) fn view<'a>(app: &'a App, l: Look) -> Element<'a, Message> {
    let p = l.pal;
    let c = &app.connection;
    let header = row![
        text("Masters")
            .size(l.ui(15.0))
            .font(SEMIBOLD)
            .color(p.text),
        Space::new().width(Fill),
        l.icon_btn(Icon::X, 14.0, false, msg(ConnMsg::Close)),
    ]
    .align_y(Center);
    let mut content = column![header].spacing(12);
    if let Some(status) = &c.status {
        content = content.push(status_line(l, status));
    }
    content = content.push(
        row![
            list(l, c),
            container(Space::new())
                .width(1)
                .height(Fill)
                .style(theme::flat(p.border)),
            container(right(l, c)).width(Fill),
        ]
        .spacing(14)
        .height(Fill),
    );
    let panel = container(content)
        .padding(20)
        .width(Fill)
        .height(Fill)
        .style(move |_| container::Style {
            background: Some(p.surface.into()),
            border: iced::Border {
                color: p.border_strong,
                width: 1.0,
                radius: 14.0.into(),
            },
            ..Default::default()
        });
    let panel = shadowed(panel, modal_shadow(p.dark, 1.0), PANEL_RADIUS);
    // Presses on the panel must not reach the scrim.
    let panel = mouse_area(panel).on_press(Message::Noop);
    let dim = Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.5 } else { 0.28 });
    let layer = container(
        container(panel)
            .max_width(PANEL_W)
            .max_height(640)
            .width(Fill),
    )
    .width(Fill)
    .height(Fill)
    .center(Fill)
    .padding(24)
    .style(theme::flat(dim));
    mouse_area(layer)
        .on_press(msg(ConnMsg::Close))
        .interaction(mouse::Interaction::Idle)
        .into()
}

pub(crate) fn add_view<'a>(app: &'a App, l: Look, add: &'a super::AddForm) -> Element<'a, Message> {
    crate::wizard::modal(
        l,
        master::add_form(
            l,
            &app.connection,
            add,
            matches!(app.link, crate::app::Link::Live(_)),
        ),
    )
}

pub(crate) fn device_rename_view<'a>(
    l: Look,
    edit: &'a crate::app::NameEdit<client_state::re_exports::DeviceId>,
) -> Element<'a, Message> {
    let field = iced::widget::text_input("Device name", &edit.name)
        .on_input(|text| msg(ConnMsg::RenameText(text)))
        .on_submit(msg(ConnMsg::RenameSubmit))
        .style(theme::field(l.pal))
        .padding(8)
        .id("rename-device");
    edit_panel(
        l,
        column![
            l.label("Rename device", 15.0, l.pal.text),
            field,
            row![
                action(l, "Cancel", Some(ConnMsg::RenameCancel)),
                action(l, "Save", Some(ConnMsg::RenameSubmit))
            ]
            .spacing(8),
        ]
        .spacing(10)
        .into(),
    )
}

pub(crate) fn revoke_view(
    app: &App,
    l: Look,
    target: client_state::view::Q<client_state::re_exports::DeviceId>,
) -> Element<'_, Message> {
    let name = app
        .connection
        .detail
        .as_ref()
        .filter(|detail| detail.master == target.master())
        .and_then(|detail| detail.devices.as_ref())
        .and_then(|devices| devices.iter().find(|row| row.id == *target.id()))
        .map_or("this device", |row| row.name.as_str());
    edit_panel(
        l,
        column![
            l.label(format!("Revoke access for {name}?"), 15.0, l.pal.text),
            row![
                action(l, "Cancel", Some(ConnMsg::RevokeCancel)),
                danger(l, "Revoke", ConnMsg::RevokeConfirm)
            ]
            .spacing(8),
        ]
        .spacing(10)
        .into(),
    )
}

pub(crate) fn remove_view(app: &App, l: Look, ask: super::RemoveAsk) -> Element<'_, Message> {
    let Some(master) = app.connection.entry(ask.master) else {
        return Space::new().into();
    };
    edit_panel(l, master::remove_confirm(l, master, ask.revoke))
}

fn edit_panel(l: Look, content: Element<'_, Message>) -> Element<'_, Message> {
    let p = l.pal;
    let panel = container(crate::wizard::anchored(content))
        .max_width(460)
        .padding(18)
        .style(theme::bordered(p, p.surface, theme::R_MD));
    container(panel)
        .center(Fill)
        .style(theme::flat(theme::alpha(p.bg, 0.6)))
        .into()
}
