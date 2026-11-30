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
use super::super::{
    ConnMsg, Connections, MasterEntry, Opts, connect_blocked, connect_form, connect_primary,
};
use super::{action, danger, detail, heading};
use crate::wizard::{outline, solid};

/// The connect form with its own Cancel and Connect buttons.
pub(super) fn add_form(l: Look, c: &Connections, live: bool) -> Element<'_, Message> {
    let p = l.pal;
    let blocked = connect_blocked(c, live);
    let opts = Opts {
        device: true,
        explain: false,
        enter: true,
    };
    let go = blocked.is_none().then(|| msg(ConnMsg::ConnectGo));
    let mut buttons = row![Space::new().width(Fill)].spacing(8).align_y(Center);
    if let Some(reason) = blocked {
        buttons = buttons.push(l.label(reason, 12.0, p.muted));
    }
    buttons = buttons
        .push(outline(l, "Cancel", msg(ConnMsg::AddCancel)))
        .push(solid(l, connect_primary(c), go));
    scrollable(
        column![
            heading(l, "ADD A MASTER"),
            connect_form(l, c, opts),
            buttons
        ]
        .spacing(14),
    )
    .height(Fill)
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
        col = col.push(detail::view(l, m, d));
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
            "Forget this master on this computer: its device key, cached sessions and unsent changes.",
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
