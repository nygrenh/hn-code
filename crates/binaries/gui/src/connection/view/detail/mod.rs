//! The selected master's devices and invites.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{DeviceInfoView, InviteInfoView};
use iced::widget::{Space, button, column, container, row, text_input};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::theme;
use crate::ui::{Look, MEDIUM};

use super::super::update::msg;
use super::super::{ConnMsg, Detail, MasterEntry, TTL_CHOICES};
use super::{action, danger, heading};

fn device_row<'a>(l: Look, d: &'a Detail, row_: &'a DeviceInfoView) -> Element<'a, Message> {
    let p = l.pal;
    let mut name = row![l.label(row_.name.as_str(), 12.5, p.text).font(MEDIUM)]
        .spacing(6)
        .align_y(Center);
    if row_.this_device {
        name = name.push(l.label("this device", 11.0, p.accent));
    }
    let state = row_.revoked_at.map_or_else(
        || format!("{}  ·  last seen {}", row_.kind, row_.last_seen),
        |at| format!("{}  ·  revoked {at}", row_.kind),
    );
    let info = column![name, l.label(state, 11.0, p.faint)].spacing(2);
    let mut line = row![info.width(Fill)].spacing(6).align_y(Center);
    if row_.revoked_at.is_none() {
        match (&d.rename, d.confirm_revoke) {
            (Some((id, text)), _) if *id == row_.id => {
                let field = text_input("Device name", text)
                    .on_input(|s| msg(ConnMsg::RenameText(s)))
                    .on_submit(msg(ConnMsg::RenameSubmit))
                    .padding([3, 8])
                    .width(180)
                    .style(theme::field(p));
                line = line
                    .push(field)
                    .push(action(l, "Save", Some(ConnMsg::RenameSubmit)))
                    .push(action(l, "Cancel", Some(ConnMsg::RenameCancel)));
            }
            (_, Some(id)) if id == row_.id => {
                let what = if row_.this_device {
                    "Revoke this device? It disconnects now."
                } else {
                    "Revoke it?"
                };
                line = line
                    .push(l.label(what, 12.0, p.amber))
                    .push(action(l, "Cancel", Some(ConnMsg::RevokeCancel)))
                    .push(danger(l, "Revoke", ConnMsg::RevokeConfirm));
            }
            _ => {
                line = line
                    .push(action(l, "Rename", Some(ConnMsg::RenameStart(row_.id))))
                    .push(danger(l, "Revoke", ConnMsg::RevokeAsk(row_.id)));
            }
        }
    }
    line.into()
}

fn invite_row(l: Look, row_: &InviteInfoView) -> Element<'_, Message> {
    let p = l.pal;
    let label = if row_.label.is_empty() {
        "(no label)"
    } else {
        row_.label.as_str()
    };
    let open = row_.used_at.is_none();
    let state = match (row_.used_at, row_.used_by) {
        (Some(at), Some(device)) => format!("used {at} by {}", device.to_short_string()),
        (Some(at), None) => format!("used {at}"),
        _ => format!(
            "expires {}  ·  {} attempts left",
            row_.expires_at, row_.attempts_left
        ),
    };
    let info = column![l.label(label, 12.5, p.text), l.label(state, 11.0, p.faint)].spacing(2);
    let mut line = row![info.width(Fill)].align_y(Center);
    if open {
        line = line.push(danger(l, "Revoke", ConnMsg::RevokeInvite(row_.id)));
    }
    line.into()
}

/// The invite just created: masked until the user asks, with a copy button.
fn created(l: Look, d: &Detail) -> Option<Element<'_, Message>> {
    let p = l.pal;
    let invite = d.created.as_ref()?;
    let link: Element<'_, Message> = match d.shown_link() {
        Some(link) => l.mono(link, 11.5, p.text).into(),
        None => l.label("tau://pair?•••• (hidden)", 12.0, p.faint).into(),
    };
    let mut buttons = row![Space::new().width(Fill)].spacing(8);
    if !d.revealed {
        buttons = buttons.push(action(l, "Show link", Some(ConnMsg::RevealLink)));
    }
    buttons = buttons
        .push(action(l, "Copy link", Some(ConnMsg::CopyLink)))
        .push(action(l, "Done", Some(ConnMsg::DismissCreated)));
    let col = column![
        l.label(
            format!(
                "New invite; works once until {}. Anyone with the link can pair.",
                invite.expires_at
            ),
            12.0,
            p.amber
        ),
        link,
        l.label("On the other device, open Masters → Add master, paste this link, name the device and choose Pair. CLI: tau masters add <link>. Use this new link once; an old redeemed link cannot connect another device.", 12.0, p.muted),
        buttons,
    ]
    .spacing(8);
    Some(
        container(col)
            .padding(10)
            .style(theme::bordered(p, p.raised, theme::R_MD))
            .into(),
    )
}

fn create_form(l: Look, d: &Detail) -> Element<'_, Message> {
    if d.invite_review {
        return column![
            l.label(
                format!(
                    "Review: connect one new device with label ‘{}’; expires in {} minutes.",
                    d.invite_label, d.ttl_minutes
                ),
                13.0,
                l.pal.text
            ),
            row![
                action(l, "Back", Some(ConnMsg::BackInvite)),
                action(l, "Create connection link", Some(ConnMsg::CreateInvite))
            ]
            .spacing(8)
        ]
        .spacing(8)
        .into();
    }
    let p = l.pal;
    let label = text_input("Invite label", &d.invite_label)
        .on_input(|s| msg(ConnMsg::InviteLabel(s)))
        .on_submit(msg(ConnMsg::ReviewInvite))
        .padding([4, 8])
        .style(theme::field(p));
    let mut ttl = row![l.label("Expires in", 12.0, p.muted)]
        .spacing(4)
        .align_y(Center);
    for minutes in TTL_CHOICES {
        let on = d.ttl_minutes == minutes;
        ttl = ttl.push(
            button(l.label(
                format!("{minutes} min"),
                12.0,
                if on { p.text } else { p.muted },
            ))
            .padding([3, 8])
            .style(theme::ghost(p, on, theme::R_SM))
            .on_press(msg(ConnMsg::InviteTtl(minutes))),
        );
    }
    row![
        label,
        ttl,
        action(l, "Review connection link", Some(ConnMsg::ReviewInvite))
    ]
    .spacing(8)
    .align_y(Center)
    .into()
}

/// Devices, then invites, of `m`; lists load once the master is connected.
pub(super) fn view<'a>(
    l: Look,
    m: &'a MasterEntry,
    d: &'a Detail,
    busy: bool,
) -> Element<'a, Message> {
    let p = l.pal;
    let refresh = action(l, "Refresh", m.ready().then_some(ConnMsg::Refresh));
    let mut col =
        column![row![heading(l, "DEVICES"), Space::new().width(Fill), refresh].align_y(Center)]
            .spacing(8);
    match &d.devices {
        Some(rows) => {
            for row_ in rows {
                col = col.push(device_row(l, d, row_));
            }
        }
        None if m.ready() => col = col.push(l.label("Loading…", 12.0, p.faint)),
        None => {
            col = col.push(l.label("Connect the master to see its devices.", 12.0, p.faint));
        }
    }
    col = col
        .push(Space::new().height(6))
        .push(heading(l, "CONNECT ANOTHER DEVICE"))
        .push(l.label("1 · Select a connected master above. 2 · Label the new device and choose an expiry. 3 · Review and create a fresh link.", 12.0, p.muted));
    if let Some(card) = created(l, d) {
        col = col.push(card);
    }
    if busy {
        col = col.push(l.label("Creating connection link…", 12.0, p.muted));
    } else if m.ready() {
        col = col.push(create_form(l, d));
    }
    match &d.invites {
        Some(rows) if rows.is_empty() => col = col.push(l.label("No invites.", 12.0, p.faint)),
        Some(rows) => {
            for row_ in rows {
                col = col.push(invite_row(l, row_));
            }
        }
        None => {}
    }
    col.into()
}
