//! The add-master form and the selected master's settings and removal.
use crate::prelude::*;

use client_state::view::MasterPhase;
use iced::widget::{Space, checkbox, column, container, row, scrollable, text_input};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::model::phase_text;
use crate::theme;
use crate::ui::{Look, SEMIBOLD};

use super::super::update::msg;
use super::super::{ConnMsg, Connections, MasterEntry, SecretText};
use super::{action, danger, detail, heading};

/// The paste dialog. The field is masked and emptied after every submit.
pub(super) fn add_form(l: Look, c: &Connections) -> Element<'_, Message> {
    let p = l.pal;
    let busy = c.pairing.is_some();
    let uri = text_input("tau://pair?…", c.add.uri.expose())
        .secure(true)
        .on_input(|s| msg(ConnMsg::InviteText(SecretText::new(s))))
        .on_submit(msg(ConnMsg::SubmitInvite))
        .padding([6, 10])
        .style(theme::field(p));
    let label = text_input("Label (optional)", &c.add.label)
        .on_input(|s| msg(ConnMsg::LabelText(s)))
        .padding([6, 10])
        .style(theme::field(p));
    let device = text_input("This device's name", &c.add.device_name)
        .on_input(|s| msg(ConnMsg::DeviceNameText(s)))
        .padding([6, 10])
        .style(theme::field(p));
    let submit = (!busy && !c.add.uri.is_blank()).then_some(ConnMsg::SubmitInvite);
    column![
        heading(l, "ADD MASTER"),
        l.label(
            "Paste an invite from `tau-master invite` or another device's Connection links.",
            12.0,
            p.muted
        ),
        uri,
        label,
        device,
        row![
            Space::new().width(Fill),
            action(l, "Cancel", Some(ConnMsg::AddCancel)),
            action(l, "Pair", submit),
        ]
        .spacing(8),
    ]
    .spacing(10)
    .into()
}

/// The selected master: connection, settings, removal, then devices and invites.
pub(super) fn detail<'a>(l: Look, c: &'a Connections, m: &'a MasterEntry) -> Element<'a, Message> {
    let p = l.pal;
    let toggle = c.auto_connect_of(m);
    let auto = checkbox(toggle.on)
        .label("Connect when Tau starts")
        .text_size(l.ui(12.5))
        .on_toggle_maybe((!toggle.saving).then_some(move |on| msg(ConnMsg::AutoConnect(m.id, on))));
    let mut actions = row![auto, Space::new().width(Fill)]
        .spacing(8)
        .align_y(Center);
    if m.can_connect() {
        actions = actions.push(action(l, "Connect now", Some(ConnMsg::Connect(m.id))));
    } else if !m.phase.is_terminal() && m.phase != MasterPhase::Disconnected {
        actions = actions.push(action(l, "Disconnect", Some(ConnMsg::Disconnect(m.id))));
    }
    if c.removing != Some(m.id) {
        actions = actions.push(danger(l, "Remove…", ConnMsg::RemoveAsk(m.id)));
    }
    let mut col = column![
        row![
            l.label(m.label.as_str(), 15.0, p.text).font(SEMIBOLD),
            Space::new().width(Fill),
            l.label(phase_text(m.phase), 12.0, p.muted),
        ]
        .align_y(Center),
        l.mono(m.id.to_short_string(), 11.0, p.faint),
        l.mono(m.endpoints.join("  "), 11.0, p.faint),
    ]
    .spacing(6);
    if let Some(hint) = m.hint() {
        col = col.push(l.label(hint, 12.0, p.amber));
    }
    col = col.push(actions);
    if let Some(ask) = c.remove.filter(|ask| ask.master == m.id) {
        col = col.push(remove_confirm(l, m, ask.revoke));
    }
    if c.removing == Some(m.id) {
        col = col.push(l.label("Removing…", 12.0, p.muted));
    }
    if let Some(d) = c.detail.as_ref().filter(|d| d.master == m.id) {
        col = col.push(detail::view(
            l,
            m,
            d,
            c.requests
                .values()
                .any(|request| *request == crate::connection::Request::CreateInvite(m.id)),
        ));
    }
    scrollable(col.spacing(12)).height(Fill).into()
}

fn remove_confirm(l: Look, m: &MasterEntry, revoke: bool) -> Element<'_, Message> {
    let p = l.pal;
    let can_revoke = m.ready() && m.device.is_some();
    let revoke_box = checkbox(revoke && can_revoke)
        .label("Revoke this device on the master first")
        .text_size(l.ui(12.0))
        .on_toggle_maybe(can_revoke.then_some(|on| msg(ConnMsg::RemoveRevoke(on))));
    let mut col = column![
        l.label(
            "Forget this master here: its device key, cached sessions and unsent changes.",
            12.0,
            p.muted
        ),
        revoke_box,
    ]
    .spacing(8);
    if !can_revoke {
        col = col.push(l.label("Connect the master to revoke this device.", 11.5, p.faint));
    }
    col = col.push(
        row![
            Space::new().width(Fill),
            action(l, "Cancel", Some(ConnMsg::RemoveCancel)),
            danger(l, "Remove", ConnMsg::RemoveConfirm),
        ]
        .spacing(8),
    );
    container(col)
        .padding(10)
        .style(theme::bordered(p, p.raised, theme::R_MD))
        .into()
}
