//! The add-master form and the selected master's settings and removal.
use crate::prelude::*;

use crate::theme::{Control, Type};

use crate::ui::Spacing;

use client_state::view::MasterPhase;
use iced::widget::{Space, column, container, row};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::model::phase_text;
use crate::theme;
use crate::ui::{Ctx, SEMIBOLD, SwitchState, switch};

use super::super::update::msg;
use super::super::{Busy, ConnMsg, Connections, LocalAction, LocalState, Locality, MasterEntry};
use super::{action, danger, detail, heading};

/// The selected master: connection, settings, removal, then devices and invites.
pub(super) fn detail<'a>(l: Ctx, c: &'a Connections, m: &'a MasterEntry) -> Element<'a, Message> {
    let p = l.pal;
    let toggle = c.auto_connect_of(m);
    let master = m.id;
    let state = if toggle.saving {
        SwitchState::Disabled(client_present::Wording::label(
            "Saving the connection preference",
        ))
    } else {
        SwitchState::Enabled(Box::new(move |on| msg(ConnMsg::AutoConnect(master, on))))
    };
    let auto = switch(l, "Connect when hn-code starts", toggle.on, state);
    let mut actions = row![auto, Space::new().width(Fill)]
        .spacing(l.space(Spacing::Md))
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
            l.label(m.label.as_str(), Type::Subhead, p.text)
                .font(SEMIBOLD),
            Space::new().width(Fill),
            l.label(phase_text(m.phase), Type::Small, p.muted),
        ]
        .align_y(Center),
        l.mono(m.endpoints.join("  "), Type::Caption, p.faint),
    ]
    .spacing(l.space(Spacing::Sm));
    if let Some(hint) = m.hint() {
        col = col.push(l.label(hint, Type::Small, p.amber));
    }
    let local = c.local_data_dir.is_some() && c.local.locality(c, m) != Locality::Remote;
    if let Some(advice) = m.version_advice(local) {
        col = col.push(l.label(advice.headline.to_string(), Type::Small, p.amber));
        if let Some(detail) = advice.detail {
            col = col.push(l.label(detail.to_string(), Type::Small, p.muted));
        }
    }
    col = col.push(actions);
    if c.local_data_dir.is_some() && c.local.locality(c, m) != Locality::Remote {
        col = col.push(local_section(l, c, m));
    }
    if c.removing == Some(m.id) {
        col = col.push(l.label("Removing…", Type::Small, p.muted));
    }
    if let Some(d) = c.detail.as_ref().filter(|d| d.master == m.id) {
        col = col.push(detail::view(l, m, d));
    }
    col.spacing(l.space(Spacing::Md)).into()
}

pub(super) fn remove_confirm(
    l: Ctx,
    owner: crate::app::LayerId,
    m: &MasterEntry,
    revoke: bool,
) -> Element<'_, Message> {
    let p = l.pal;
    let can_revoke = m.ready() && m.device.is_some();
    let state = if can_revoke {
        SwitchState::Enabled(Box::new(move |on| {
            crate::app::layers::owned_action(owner, msg(ConnMsg::RemoveRevoke(on)))
        }))
    } else {
        SwitchState::Disabled(client_present::Wording::label(
            "Connect the master to revoke this device",
        ))
    };
    let revoke_box = switch(
        l,
        "Revoke this device on the master first",
        revoke && can_revoke,
        state,
    );
    let mut col = column![
        l.label(
            "Forget this master on this computer: its device key, cached sessions and unsent changes.",
            Type::Small,
            p.muted
        ),
        revoke_box,
    ]
    .spacing(l.space(Spacing::Md));
    if !can_revoke {
        col = col.push(l.label(
            "Connect the master to revoke this device.",
            Type::Caption,
            p.faint,
        ));
    }
    col.into()
}

/// Status and controls of the master running on this computer.
fn local_section<'a>(l: Ctx, c: &'a Connections, m: &'a MasterEntry) -> Element<'a, Message> {
    let p = l.pal;
    let busy = c.local.busy;
    let idle = busy.is_none() && !c.starting_local;
    let status = match (&c.local.state, busy) {
        (_, Some(Busy::Doing(action))) => action.progress().to_owned(),
        (_, Some(Busy::Checking)) => "Checking…".to_owned(),
        (LocalState::Running { address, version }, None) => {
            format!("Running at {address}  ·  version {version}")
        }
        (LocalState::Stopped, None) => "Not running".to_owned(),
        (LocalState::Unknown, None) => "Status unknown".to_owned(),
    };
    let tone = match (&c.local.state, busy) {
        (LocalState::Running { .. }, None) => p.green,
        (LocalState::Stopped, None) => p.red,
        _ => p.amber,
    };
    let locality = c.local.locality(c, m);
    if locality == Locality::Other && busy.is_none() {
        return column![
            heading(l, "ON THIS COMPUTER"),
            l.label(
                format!("A different master runs on this computer ({status}), not this one."),
                Type::Small,
                p.text
            ),
            row![
                Space::new().width(Fill),
                action(l, "Open log folder", Some(ConnMsg::OpenLog))
            ],
        ]
        .spacing(l.space(Spacing::Sm))
        .into();
    }
    let running = matches!(c.local.state, LocalState::Running { .. });
    let go = |label, action, on| action_if(l, label, on, ConnMsg::LocalDo(m.id, action));
    let buttons = row![
        go("Start", LocalAction::Start, idle && !running),
        go("Stop", LocalAction::Stop, idle && running),
        go("Restart", LocalAction::Restart, idle && running),
        action(l, "Refresh", idle.then_some(ConnMsg::LocalRefresh(m.id))),
        Space::new().width(Fill),
        action(l, "Open log folder", Some(ConnMsg::OpenLog)),
    ]
    .spacing(l.space(Spacing::Md))
    .align_y(Center);
    let mut col = column![
        heading(
            l,
            if locality == Locality::This {
                "ON THIS COMPUTER"
            } else {
                "MAY BE ON THIS COMPUTER"
            }
        ),
        row![
            l.status_dot(tone, Control::DotLg, busy.is_some()),
            l.label(status, Type::Small, p.text)
        ]
        .spacing(l.space(Spacing::Md))
        .align_y(Center),
    ]
    .spacing(l.space(Spacing::Sm));
    if c.local.offers_start(c, m) {
        col = col.push(l.label(
            "This master is not running, so hn-code cannot reach it. Use Start below.",
            Type::Small,
            p.amber,
        ));
    }
    col.push(buttons).into()
}

fn action_if<'a>(l: Ctx, label: &'a str, on: bool, msg_: ConnMsg) -> Element<'a, Message> {
    action(l, label, on.then_some(msg_))
}
