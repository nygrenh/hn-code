//! Per-master connection indicators and the no-master empty state.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::MasterPhase;
use iced::widget::{Space, button, column, container, row, text};
use iced::{Center, Color, Element, Fill};

use crate::app::{App, Link, Message};
use crate::connection::ConnMsg;
use crate::model::MasterRow;
use crate::theme;
use crate::theme::Pal;
use crate::ui::{Look, SEMIBOLD};

/// The dot colour of a phase and whether it pulses.
pub(crate) fn phase_tone(p: Pal, phase: MasterPhase) -> (Color, bool) {
    match phase {
        MasterPhase::Ready => (p.green, false),
        MasterPhase::Connecting
        | MasterPhase::Handshaking
        | MasterPhase::Negotiating
        | MasterPhase::Pairing
        | MasterPhase::Backoff { .. } => (p.amber, true),
        MasterPhase::Disconnected => (p.faint, false),
        MasterPhase::Revoked
        | MasterPhase::WrongMaster
        | MasterPhase::VersionMismatch { .. }
        | MasterPhase::PairingRequired => (p.red, false),
    }
}

fn master<'a>(l: Look, m: &'a MasterRow) -> Element<'a, Message> {
    let p = l.pal;
    let (color, pulse) = phase_tone(p, m.phase);
    let line = row![
        container(l.status_dot(color, 6.0, pulse))
            .width(12)
            .center_x(12),
        container(
            l.label(m.label.as_str(), 12.5, p.muted)
                .wrapping(text::Wrapping::None)
        )
        .width(Fill)
        .clip(true),
        l.label(crate::model::master_status(m), 11.0, p.faint),
    ]
    .spacing(6)
    .align_y(Center);
    button(line)
        .width(Fill)
        .padding([3, 10])
        .style(theme::nav(p, false))
        .on_press(Message::Connection(ConnMsg::Show(m.id)))
        .into()
}

/// The MASTERS section; the pairing hint when the runtime has none.
pub(crate) fn view<'a>(app: &'a App, l: Look) -> Element<'a, Message> {
    let p = l.pal;
    let manage = button(l.label("Manage", 11.0, p.muted))
        .padding([1, 6])
        .style(theme::ghost(p, false, theme::R_SM))
        .on_press(Message::Connection(ConnMsg::Open));
    let header = row![
        l.label("MASTERS", 11.0, p.faint).font(SEMIBOLD),
        Space::new().width(Fill),
        manage
    ]
    .align_y(Center);
    let mut col = column![container(header).padding([6, 10])].spacing(1);
    if app.no_master() {
        let add = button(l.label("Add master…", 12.0, p.text))
            .padding([3, 10])
            .style(theme::outline(p))
            .on_press(Message::Connection(ConnMsg::AddOpen));
        let hint = column![
            l.label("No master connected", 12.5, p.muted),
            l.label("Connect one to start.", 11.5, p.faint),
            add,
        ]
        .spacing(4);
        return col.push(container(hint).padding([4, 10])).into();
    }
    let status = match &app.link {
        Link::Starting => Some("Starting the client…"),
        Link::Down(_) => Some("Client not running"),
        Link::Demo | Link::Live(_) => None,
    };
    if let Some(status) = status {
        col = col.push(container(l.label(status, 12.0, p.faint)).padding([4, 10]));
    }
    for m in &app.model.masters {
        col = col.push(master(l, m));
    }
    col.push(Space::new().height(4)).into()
}
