//! The connect-a-device wizard as a modal over the window.
use crate::prelude::*;

use crate::ui::Spacing;

use iced::widget::{Space, button, column, container, row};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::theme;
use crate::ui::{Ctx, Field, FieldState, SEMIBOLD};
use crate::wizard::{
    Chrome, Surface, choice_card, choice_chip, done_screen, field, frame, outline, review_section,
    solid,
};

use super::{DeviceMsg, DeviceWizard, TTL_CHOICES};

const TITLE: &str = "Connect another device";

fn nav(nav: crate::wizard::Nav) -> Message {
    DeviceMsg::Nav(nav).into()
}

fn name_step<'a>(l: Ctx, app: &'a App, w: &'a DeviceWizard) -> Element<'a, Message> {
    let p = l.pal;
    let mut col = column![l.label(
        "Create a one-time connection link, then use it on the new device.",
        13.0,
        p.muted
    )]
    .spacing(Spacing::Lg.pixels());
    let ready: Vec<_> = app
        .connection
        .masters
        .iter()
        .filter(|m| m.ready())
        .collect();
    if ready.len() > 1 {
        let mut cards = column![].spacing(Spacing::Sm.pixels());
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
    let label = Field::new(
        l,
        "Device name",
        "e.g. Phone",
        &w.label,
        FieldState::Editable(Box::new(|s| DeviceMsg::Label(s).into())),
    )
    .quiet();
    let error = w.blocked().filter(|_| w.flow.attempted()).map(String::from);
    col = col.push(field(
        l,
        "Name for the new device (optional)",
        Some("Helps you recognise the link in the list of open links."),
        error,
        label,
    ));
    let mut ttl = row![].spacing(Spacing::Sm.pixels());
    for minutes in TTL_CHOICES {
        let on = w.ttl_minutes == minutes;
        ttl = ttl.push(choice_chip(
            l,
            format!("{minutes} minutes"),
            on,
            DeviceMsg::Ttl(minutes).into(),
        ));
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

fn review_step<'a>(l: Ctx, app: &'a App, w: &'a DeviceWizard) -> Element<'a, Message> {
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

fn link_screen<'a>(l: Ctx, w: &'a DeviceWizard) -> Element<'a, Message> {
    let p = l.pal;
    if let Some(name) = &w.paired {
        let detail = format!("{name} can now use this master.");
        let done = DeviceMsg::Nav(crate::wizard::Nav::Primary).into();
        return done_screen(l, format!("{name} is connected"), detail, "Done", done);
    }
    let shown = w.shown_link();
    let link: Element<'_, Message> = match shown {
        Some(link) => l.mono(link, 11.5, p.text).into(),
        None => l
            .label("hn-code://pair?•••• (hidden)", 12.0, p.faint)
            .into(),
    };
    let expires = w.invite.as_ref().map_or_else(String::new, |c| {
        format!("It works once. {}.", l.clock.expiry(c.expires_at))
    });
    let mut buttons = row![].spacing(Spacing::Md.pixels());
    if !w.revealed {
        buttons = buttons.push(outline(l, "Show link", DeviceMsg::Reveal.into()));
    }
    buttons = buttons.push(outline(l, "Copy link", DeviceMsg::Copy.into()));
    column![
        l.label("Your connection link is ready", 18.0, p.text).font(SEMIBOLD),
        l.label(
            "On the new device, open hn-code, choose Connect to a master on another computer and paste this link.",
            13.0,
            p.muted
        ),
        container(link).padding(Spacing::Md.pixels()).width(Fill).style(theme::bordered(p, p.raised, theme::R_MD)),
        buttons,
        row![l.status_dot(p.amber, 8.0, true), l.label("Waiting for the new device to connect…", 13.0, p.text)]
            .spacing(Spacing::Md.pixels())
            .align_y(Center),
        l.label(expires, 12.0, p.faint),
        Space::new().height(Fill),
        row![Space::new().width(Fill), solid(l, "Close", Some(DeviceMsg::Nav(crate::wizard::Nav::Primary).into()))],
    ]
    .spacing(Spacing::Lg.pixels())
    .height(Fill)
    .into()
}

/// The wizard modal, when open.
pub(crate) fn view<'a>(app: &'a App, l: Ctx) -> Option<Element<'a, Message>> {
    let w = app.layers.device()?;
    let body = if w.invite.is_some() {
        crate::ui::Modal::new(
            l,
            TITLE,
            crate::ui::ModalSize::Medium,
            link_screen(l, w),
            [],
            None,
        )
        .into()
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
            Surface::Overlay,
        )
    };
    Some(body)
}
