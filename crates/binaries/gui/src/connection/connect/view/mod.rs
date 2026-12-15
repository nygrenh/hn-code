//! The mounted master-connection form.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::{Radius, Type};

use iced::widget::{column, container, row};
use iced::{Center, Element, Fill};

use crate::app::{LayerId, Message};
use crate::form::Validate;
use crate::theme;
use crate::ui::{
    Action, ActionKind, ActionState, Ctx, Field, FieldState, Modal, ModalSize, Spacing,
};
use crate::wizard::{choice_card, field};

use super::super::update::msg;
use super::super::{ConnMsg, Connections, SecretText};
use super::{
    AddForm, ConnectField, ConnectMode, DEVICE_NAME_ID, LINK_ID, MASTER_LABEL_ID, connect_primary,
    unavailable,
};

fn input<'a>(
    l: Ctx,
    placeholder: &'a str,
    value: &'a str,
    on: Option<fn(String) -> ConnMsg>,
) -> Field<'a> {
    let state = match on {
        Some(change) => FieldState::Editable(Box::new(move |text| msg(change(text)))),
        None => FieldState::Disabled(client_present::Wording::label(
            "Wait for the connection attempt to finish",
        )),
    };
    Field::new(l, placeholder, placeholder, value, state).quiet()
}

fn link_field<'a>(
    l: Ctx,
    add: &'a AddForm,
    idle: bool,
    error: Option<&'static str>,
) -> Element<'a, Message> {
    let p = l.pal;
    let state = if idle {
        FieldState::Editable(Box::new(|text| {
            msg(ConnMsg::InviteText(SecretText::new(text)))
        }))
    } else {
        FieldState::Disabled(client_present::Wording::label(
            "Wait for the connection attempt to finish",
        ))
    };
    let mut link = Field::new(
        l,
        "Connection link",
        "hn-code://pair?…",
        add.values().uri.expose(),
        state,
    )
    .secure(!add.reveal)
    .id(LINK_ID)
    .hint("Create a link on another device that is already connected to the master.");
    if let Some(reason) = error {
        link = link.error(reason);
    }
    let link = if idle {
        link.on_submit(msg(ConnMsg::ConnectGo))
    } else {
        link
    };
    let label = if add.reveal { "Hide link" } else { "Show link" };
    let toggle = Action::new(
        label,
        ActionKind::Ghost,
        ActionState::Enabled(msg(ConnMsg::ToggleReveal)),
    )
    .view(l);
    let mut col = column![
        row![link, toggle]
            .spacing(l.space(Spacing::Sm))
            .align_y(Center)
    ]
    .spacing(l.space(Spacing::Sm));
    if error.is_none() && !add.values().uri.is_blank() {
        col = col.push(l.label("This link looks usable.", Type::Small, p.green));
    }
    col.into()
}

/// The mounted connection form, with fixed actions and a scoped owner.
pub(in crate::connection) fn view<'a>(
    l: Ctx,
    c: &'a Connections,
    owner: LayerId,
    add: &'a AddForm,
    live: bool,
) -> Element<'a, Message> {
    let p = l.pal;
    let idle = c.pairing.is_none() && !c.starting_local;
    let values = add.values();
    let mode = values.mode;
    let issues = add.validate();
    let issue = |field| {
        issues
            .iter()
            .find(|issue| issue.field == field)
            .filter(|_| add.attempted || field == ConnectField::Link && !values.uri.is_blank())
            .map(|issue| issue.issue.text())
    };
    let mut col = column![].spacing(l.space(Spacing::Lg));
    let local = choice_card(
        l,
        "On this computer (recommended)",
        "hn-code starts a master here. It keeps running after you close hn-code.",
        mode == ConnectMode::Local,
        msg(ConnMsg::ConnectMode(ConnectMode::Local)),
    );
    let remote = choice_card(
        l,
        "On another computer",
        "Connect to a master that already runs, using a connection link.",
        mode == ConnectMode::Remote,
        msg(ConnMsg::ConnectMode(ConnectMode::Remote)),
    );
    col = col.push(column![local, remote].spacing(l.space(Spacing::Md)));
    if mode == ConnectMode::Remote {
        col = col.push(link_field(l, add, idle, issue(ConnectField::Link)));
        let name = field(
            l,
            "Name for this master (optional)",
            None::<&str>,
            issue(ConnectField::MasterLabel).map(str::to_owned),
            input(
                l,
                "e.g. Home server",
                &values.label,
                idle.then_some(ConnMsg::LabelText),
            )
            .id(MASTER_LABEL_ID),
        );
        col = col.push(name);
    }
    col = col.push(field(
        l,
        "This device's name",
        Some("Shown in the master's device list."),
        issue(ConnectField::DeviceName).map(str::to_owned),
        input(
            l,
            "e.g. Work laptop",
            &values.device_name,
            idle.then_some(ConnMsg::DeviceNameText),
        )
        .id(DEVICE_NAME_ID),
    ));
    if !idle {
        let what = if c.starting_local {
            "Starting the master on this computer…"
        } else {
            "Connecting…"
        };
        col = col.push(
            container(l.label(what, Type::Body, p.amber))
                .width(Fill)
                .padding(l.space(Spacing::Md))
                .style(theme::bordered(
                    p,
                    theme::alpha(p.amber, 0.12),
                    l.radius(Radius::Md),
                )),
        );
    }
    if idle
        && c.connect_feedback_owner == Some(owner)
        && let Some(status) = &c.status
        && status.severity() != crate::app::Severity::Info
    {
        col = col.push(super::super::view::status_line(l, status));
    }
    let state = if !idle {
        ActionState::Pending
    } else if let Some(reason) = unavailable(c, add, live) {
        ActionState::Disabled(client_present::Wording::label(reason))
    } else {
        ActionState::Enabled(msg(ConnMsg::ConnectGo))
    };
    let cancel = idle.then_some(Message::FormCancel(owner));
    let cancel_state = cancel.clone().map_or_else(
        || {
            ActionState::Disabled(client_present::Wording::label(
                "Wait for the connection attempt to finish",
            ))
        },
        ActionState::Enabled,
    );
    let modal: Element<'a, Message> = Modal::new(
        l,
        "Connect to a master",
        ModalSize::Medium,
        crate::wizard::anchored(col),
        [
            Action::new("Cancel", ActionKind::Secondary, cancel_state),
            Action::new(connect_primary(add), ActionKind::Primary, state),
        ],
        cancel,
    )
    .into();
    modal.map(move |action| Message::FormAction {
        owner,
        action: Box::new(action),
    })
}
