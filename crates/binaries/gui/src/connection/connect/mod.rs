//! The connect form: start a master here or paste a connection link, with the
//! link validated before anything is sent.
use crate::prelude::*;

use crate::ui::Spacing;

use client_state::view::InviteParts;
use iced::widget::{Space, button, column, container, row};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::theme;
use crate::ui::{Action, ActionKind, ActionState, Ctx, Field, FieldState};
use crate::wizard::{choice_card, field};

use super::update::msg;
use super::{AddForm, ConnMsg, Connections, SecretText};

/// Where the master to connect runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConnectMode {
    /// Start one on this computer.
    Local,
    /// Pair with one that already runs, using a connection link.
    Remote,
}

/// Why a pasted link cannot be used, in words; `None` for a blank or good link.
pub(crate) fn link_error(link: &SecretText) -> Option<&'static str> {
    let text = link.expose().trim();
    if text.is_empty() {
        return None;
    }
    if !text.starts_with("hn-code://pair?") {
        return Some("This is not a connection link. It starts with hn-code://pair?");
    }
    InviteParts::parse(text)
        .err()
        .map(|_| "This connection link is incomplete or damaged. Ask for a new one.")
}

/// Why the primary action cannot run yet.
pub(crate) fn connect_blocked(c: &Connections, add: &AddForm, live: bool) -> Option<&'static str> {
    if !live {
        return Some("Waiting for hn-code to finish starting");
    }
    if c.starting_local {
        return Some("Starting the master…");
    }
    if c.pairing.is_some() {
        return Some("Connecting…");
    }
    match add.mode {
        ConnectMode::Local if c.local_data_dir.is_none() => {
            Some("No place to store the master is available on this computer")
        }
        ConnectMode::Local => None,
        ConnectMode::Remote if add.uri.is_blank() => Some("Paste a connection link to continue"),
        ConnectMode::Remote => link_error(&add.uri),
    }
}

/// The primary button's label for the chosen mode.
pub(crate) const fn connect_primary(add: &AddForm) -> &'static str {
    match add.mode {
        ConnectMode::Local => "Start master and connect",
        ConnectMode::Remote => "Connect",
    }
}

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

/// What the form shows beyond the mode choice.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Opts {
    /// Ask for this device's name.
    pub(crate) device: bool,
    /// Explain what a master is.
    pub(crate) explain: bool,
    /// Whether Enter in the link field connects; off where a wizard handles Enter.
    pub(crate) enter: bool,
}

fn link_field<'a>(l: Ctx, add: &'a AddForm, idle: bool, enter: bool) -> Element<'a, Message> {
    let p = l.pal;
    let error = link_error(&add.uri)
        .or_else(|| (add.attempted && add.uri.is_blank()).then_some("Paste the link first."));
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
        add.uri.expose(),
        state,
    )
    .secure(!add.reveal)
    .id("connect-link")
    .hint("Create a link on another device that is already connected to the master.");
    if let Some(reason) = error {
        link = link.error(reason);
    }
    let link = if enter && idle {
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
            .spacing(Spacing::Sm.pixels())
            .align_y(Center)
    ]
    .spacing(Spacing::Sm.pixels());
    if error.is_none() && !add.uri.is_blank() {
        col = col.push(l.label("This link looks usable.", 12.0, p.green));
    }
    col.into()
}

/// The form body. Setup asks for the device name on its own step.
pub(crate) fn connect_form<'a>(
    l: Ctx,
    c: &'a Connections,
    add: &'a AddForm,
    opts: Opts,
) -> Element<'a, Message> {
    let p = l.pal;
    let idle = c.pairing.is_none() && !c.starting_local;
    let mode = add.mode;
    let mut col = column![].spacing(Spacing::Lg.pixels());
    if opts.explain {
        col = col.push(l.label(
            "A master is the program that runs your sessions and keeps your model keys. \
             hn-code needs one to work.",
            13.0,
            p.muted,
        ));
    }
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
    col = col.push(column![local, remote].spacing(Spacing::Md.pixels()));
    if mode == ConnectMode::Remote {
        col = col.push(link_field(l, add, idle, opts.enter));
        let name = field(
            l,
            "Name for this master (optional)",
            None::<&str>,
            None,
            input(
                l,
                "e.g. Home server",
                &add.label,
                idle.then_some(ConnMsg::LabelText),
            ),
        );
        col = col.push(name);
    }
    if opts.device {
        let name = field(
            l,
            "This device's name",
            Some("Shown in the master's device list."),
            None,
            input(
                l,
                "e.g. Work laptop",
                &add.device_name,
                idle.then_some(ConnMsg::DeviceNameText),
            ),
        );
        col = col.push(name);
    }
    if !idle {
        let what = if c.starting_local {
            "Starting the master on this computer…"
        } else {
            "Connecting…"
        };
        col = col.push(
            container(row![Space::new().width(4), l.label(what, 13.0, p.amber)])
                .width(Fill)
                .padding(Spacing::Md.pixels())
                .style(theme::bordered(p, theme::alpha(p.amber, 0.12), theme::R_MD)),
        );
    }
    col.into()
}
