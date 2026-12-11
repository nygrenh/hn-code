//! The add-master form and the selected master's settings and removal.
use crate::prelude::*;

use crate::ui::Spacing;

use client_state::view::MasterPhase;
use iced::widget::{Space, column, container, row};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::model::phase_text;
use crate::theme;
use crate::ui::{Ctx, SEMIBOLD, SwitchState, switch};

use super::super::update::msg;
use super::super::{
    AddForm, Busy, ConnMsg, Connections, LocalAction, LocalState, Locality, MasterEntry, Opts,
    connect_blocked, connect_form, connect_primary,
};
use super::{action, danger, detail, heading};
use crate::wizard::{outline, solid};

/// The connect form with its own Cancel and Connect buttons.
pub(super) fn add_form<'a>(
    l: Ctx,
    c: &'a Connections,
    add: &'a AddForm,
    live: bool,
) -> Element<'a, Message> {
    let p = l.pal;
    let blocked = connect_blocked(c, add, live);
    let opts = Opts {
        device: true,
        explain: false,
        enter: true,
    };
    let go = blocked.is_none().then(|| msg(ConnMsg::ConnectGo));
    let mut buttons = row![Space::new().width(Fill)]
        .spacing(Spacing::Md.pixels())
        .align_y(Center);
    if let Some(reason) = blocked {
        buttons = buttons.push(l.label(reason, 12.0, p.muted));
    }
    buttons = buttons
        .push(outline(l, "Cancel", msg(ConnMsg::AddCancel)))
        .push(solid(l, connect_primary(add), go));
    crate::wizard::anchored(
        column![connect_form(l, c, add, opts), buttons].spacing(Spacing::Md.pixels()),
    )
    .into()
}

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
        .spacing(Spacing::Md.pixels())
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
    .spacing(Spacing::Sm.pixels());
    if let Some(hint) = m.hint() {
        col = col.push(l.label(hint, 12.0, p.amber));
    }
    col = col.push(actions);
    if c.local_data_dir.is_some() && c.local.locality(c, m) != Locality::Remote {
        col = col.push(local_section(l, c, m));
    }
    if c.removing == Some(m.id) {
        col = col.push(l.label("Removing…", 12.0, p.muted));
    }
    if let Some(d) = c.detail.as_ref().filter(|d| d.master == m.id) {
        col = col.push(detail::view(l, m, d));
    }
    col.spacing(Spacing::Md.pixels()).into()
}

pub(super) fn remove_confirm(l: Ctx, m: &MasterEntry, revoke: bool) -> Element<'_, Message> {
    let p = l.pal;
    let can_revoke = m.ready() && m.device.is_some();
    let state = if can_revoke {
        SwitchState::Enabled(Box::new(|on| msg(ConnMsg::RemoveRevoke(on))))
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
            12.0,
            p.muted
        ),
        revoke_box,
    ]
    .spacing(Spacing::Md.pixels());
    if !can_revoke {
        col = col.push(l.label("Connect the master to revoke this device.", 11.5, p.faint));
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
                12.5,
                p.text
            ),
            row![
                Space::new().width(Fill),
                action(l, "Open log folder", Some(ConnMsg::OpenLog))
            ],
        ]
        .spacing(Spacing::Sm.pixels())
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
    .spacing(Spacing::Md.pixels())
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
            l.status_dot(tone, 7.0, busy.is_some()),
            l.label(status, 12.5, p.text)
        ]
        .spacing(Spacing::Md.pixels())
        .align_y(Center),
    ]
    .spacing(Spacing::Sm.pixels());
    if c.local.offers_start(c, m) {
        col = col.push(l.label(
            "This master is not running, so hn-code cannot reach it. Use Start below.",
            12.0,
            p.amber,
        ));
    }
    col.push(buttons).into()
}

fn action_if<'a>(l: Ctx, label: &'a str, on: bool, msg_: ConnMsg) -> Element<'a, Message> {
    action(l, label, on.then_some(msg_))
}
