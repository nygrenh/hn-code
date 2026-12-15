//! The selected master's devices and invites.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::Type;

use crate::ui::Spacing;

use client_state::view::{DeviceInfoView, InviteInfoView};
use iced::widget::{Space, button, column, container, row};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::theme;
use crate::ui::{Ctx, MEDIUM};

use super::super::update::msg;
use super::super::{ConnMsg, Detail, MasterEntry};
use super::{action, danger, heading};

fn device_row<'a>(
    l: Ctx,
    master: client_state::re_exports::MasterId,
    row_: &'a DeviceInfoView,
) -> Element<'a, Message> {
    let p = l.pal;
    let mut name = row![
        l.label(row_.name.as_str(), Type::Small, p.text)
            .font(MEDIUM)
    ]
    .spacing(l.space(Spacing::Sm))
    .align_y(Center);
    if row_.this_device {
        name = name.push(l.label("this device", Type::Caption, p.muted));
    }
    let state = row_.revoked_at.map_or_else(
        || {
            format!(
                "{}  ·  last seen {}",
                client_present::device_kind(row_.kind).headline,
                l.clock.when(row_.last_seen)
            )
        },
        |at| {
            format!(
                "{}  ·  revoked {}",
                client_present::device_kind(row_.kind).headline,
                l.clock.when(at)
            )
        },
    );
    let info = column![name, l.label(state, Type::Caption, p.faint)].spacing(l.space(Spacing::Xxs));
    let mut line = row![info.width(Fill)]
        .spacing(l.space(Spacing::Sm))
        .align_y(Center);
    if row_.revoked_at.is_none() {
        line = line
            .push(action(l, "Rename", Some(ConnMsg::RenameStart(row_.id))))
            .push(danger(
                l,
                "Revoke",
                ConnMsg::RevokeAsk(client_state::view::Q::new(master, row_.id)),
            ));
    }
    crate::app::layers::item_gate(line.into(), format!("device:{master}:{}", row_.id))
}

fn invite_row<'a>(l: Ctx, d: &'a Detail, row_: &'a InviteInfoView) -> Element<'a, Message> {
    let p = l.pal;
    let label = if row_.label.is_empty() {
        "(no name)"
    } else {
        row_.label.as_str()
    };
    let open = row_.used_at.is_none();
    let state = match (row_.used_at, row_.used_by) {
        (Some(at), Some(device)) => {
            let name = d
                .devices
                .iter()
                .flatten()
                .find(|row| row.id == device)
                .map_or("a device", |row| row.name.as_str());
            format!("used {} by {name}", l.clock.when(at))
        }
        (Some(at), None) => format!("used {}", l.clock.when(at)),
        _ => format!(
            "{}  ·  {} attempts left",
            l.clock.expiry(row_.expires_at),
            row_.attempts_left
        ),
    };
    let info = column![
        l.label(label, Type::Small, p.text),
        l.label(state, Type::Caption, p.faint)
    ]
    .spacing(l.space(Spacing::Xxs));
    let mut line = row![info.width(Fill)].align_y(Center);
    if open {
        line = line.push(danger(
            l,
            "Revoke",
            ConnMsg::RevokeInvite(client_state::view::Q::new(d.master, row_.id)),
        ));
    }
    crate::app::layers::item_gate(line.into(), format!("invite:{}:{}", d.master, row_.id))
}

/// Devices, then open connection links, of `m`; lists load once the master is connected.
pub(super) fn view<'a>(l: Ctx, m: &'a MasterEntry, d: &'a Detail) -> Element<'a, Message> {
    let p = l.pal;
    let refresh = action(l, "Refresh", m.ready().then_some(ConnMsg::Refresh));
    let mut col =
        column![row![heading(l, "DEVICES"), Space::new().width(Fill), refresh].align_y(Center)]
            .spacing(l.space(Spacing::Md));
    match &d.devices {
        Some(rows) => {
            for row_ in rows {
                col = col.push(device_row(l, m.id, row_));
            }
        }
        None if m.ready() => col = col.push(l.label("Loading…", Type::Small, p.faint)),
        None => {
            col = col.push(l.label(
                "Connect the master to see its devices.",
                Type::Small,
                p.faint,
            ));
        }
    }
    col = col.push(Space::new().height(l.space(Spacing::Sm))).push(
        row![
            heading(l, "CONNECTION LINKS"),
            Space::new().width(Fill),
            action(
                l,
                "Connect another device…",
                m.ready().then_some(ConnMsg::ConnectDevice)
            ),
        ]
        .align_y(Center),
    );
    match &d.invites {
        Some(rows) if rows.is_empty() => {
            col = col.push(l.label("No open connection links.", Type::Small, p.faint));
        }
        Some(rows) => {
            for row_ in rows {
                col = col.push(invite_row(l, d, row_));
            }
        }
        None => {}
    }
    col.into()
}
