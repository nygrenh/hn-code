//! The connect-a-device wizard as a modal over the window.
use crate::prelude::*;

use iced::widget::{Space, button, column, container, row, text_input};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::theme;
use crate::ui::{Look, SEMIBOLD};
use crate::wizard::{
    Chrome, choice_card, done_screen, field, frame, modal, outline, review_section, solid,
};

use super::{DeviceMsg, DeviceWizard, TTL_CHOICES};

const TITLE: &str = "Connect another device";

fn nav(nav: crate::wizard::Nav) -> Message {
    DeviceMsg::Nav(nav).into()
}

fn name_step<'a>(l: Look, app: &'a App, w: &'a DeviceWizard) -> Element<'a, Message> {
    let p = l.pal;
    let mut col = column![l.label(
        "Create a one-time connection link, then use it on the new device.",
        13.0,
        p.muted
    )]
    .spacing(14);
    let ready: Vec<_> = app
        .connection
        .masters
        .iter()
        .filter(|m| m.ready())
        .collect();
    if ready.len() > 1 {
        let mut cards = column![].spacing(6);
        for m in ready {
            let on = w.master == Some(m.id);
            cards = cards.push(choice_card(
                l,
                m.label.as_str(),
                "The new device will connect to this master.",
                on,
                DeviceMsg::Master(m.id).into(),
            ));
        }
        col = col.push(field(l, "Master", None::<&str>, None, cards));
    }
    let label = text_input("e.g. Phone", &w.label)
        .on_input(|s| DeviceMsg::Label(s).into())
        .padding([7, 10])
        .style(theme::field(p));
    let error = w.blocked().filter(|_| w.flow.attempted()).map(String::from);
    col = col.push(field(
        l,
        "Name for the new device (optional)",
        Some("Helps you recognise the link in the list of open links."),
        error,
        label,
    ));
    let mut ttl = row![].spacing(6);
    for minutes in TTL_CHOICES {
        let on = w.ttl_minutes == minutes;
        ttl = ttl.push(
            button(l.label(
                format!("{minutes} minutes"),
                12.5,
                if on { p.text } else { p.muted },
            ))
            .padding([6, 12])
            .style(theme::outline(p))
            .on_press(DeviceMsg::Ttl(minutes).into()),
        );
    }
    col.push(field(
        l,
        "Link works for",
        Some("It can be used once, and stops working after this time."),
        None,
        ttl,
    ))
    .into()
}

fn review_step<'a>(l: Look, app: &'a App, w: &'a DeviceWizard) -> Element<'a, Message> {
    let master = w
        .master
        .map_or_else(String::new, |m| app.connection.label(m));
    let name = if w.label.trim().is_empty() {
        String::from("(none)")
    } else {
        w.label.trim().to_owned()
    };
    review_section(
        l,
        "Connection link",
        &[
            ("Master", master),
            ("New device", name),
            ("Valid for", format!("{} minutes, one use", w.ttl_minutes)),
        ],
        DeviceMsg::Nav(crate::wizard::Nav::Edit(0)).into(),
    )
}

fn link_screen<'a>(l: Look, app: &'a App, w: &'a DeviceWizard) -> Element<'a, Message> {
    let p = l.pal;
    if let Some(name) = &w.paired {
        let detail = format!("{name} can now use this master.");
        let done = DeviceMsg::Nav(crate::wizard::Nav::Primary).into();
        return done_screen(l, format!("{name} is connected"), detail, "Done", done);
    }
    let detail = app.connection.detail.as_ref();
    let shown = detail.and_then(|d| d.shown_link());
    let link: Element<'_, Message> = match shown {
        Some(link) => l.mono(link, 11.5, p.text).into(),
        None => l.label("tau://pair?•••• (hidden)", 12.0, p.faint).into(),
    };
    let expires = detail
        .and_then(|d| d.created.as_ref())
        .map_or_else(String::new, |c| {
            format!("It works once and expires {}.", c.expires_at)
        });
    let mut buttons = row![].spacing(8);
    if !w.revealed {
        buttons = buttons.push(outline(l, "Show link", DeviceMsg::Reveal.into()));
    }
    buttons = buttons.push(outline(l, "Copy link", DeviceMsg::Copy.into()));
    column![
        l.label("Your connection link is ready", 18.0, p.text).font(SEMIBOLD),
        l.label(
            "On the new device, open Tau, choose Connect to a master on another computer and paste this link.",
            13.0,
            p.muted
        ),
        container(link).padding(10).width(Fill).style(theme::bordered(p, p.raised, theme::R_MD)),
        buttons,
        row![l.status_dot(p.amber, 8.0, true), l.label("Waiting for the new device to connect…", 13.0, p.text)]
            .spacing(8)
            .align_y(Center),
        l.label(expires, 12.0, p.faint),
        Space::new().height(Fill),
        row![Space::new().width(Fill), solid(l, "Close", Some(DeviceMsg::Nav(crate::wizard::Nav::Primary).into()))],
    ]
    .spacing(14)
    .height(Fill)
    .into()
}

/// The wizard modal, when open.
pub(crate) fn view<'a>(app: &'a App, l: Look) -> Option<Element<'a, Message>> {
    let w = app.connection.device.as_ref()?;
    let body = if w.invite.is_some() {
        link_screen(l, app, w)
    } else {
        let step = if w.flow.is_last() {
            review_step(l, app, w)
        } else {
            name_step(l, app, w)
        };
        let blocked = w.blocked().map(String::from);
        let primary = if w.flow.is_last() {
            "Create link"
        } else {
            "Next"
        };
        frame(
            l,
            Chrome {
                title: TITLE,
                flow: &w.flow,
                body: step,
                primary,
                blocked,
                cancel: Some("Cancel"),
                back: true,
                wrap: nav,
            },
        )
    };
    Some(modal(l, body))
}
