//! The connect-a-device wizard as a modal over the window.
use crate::prelude::*;

use crate::theme::{Control, Radius, Type};

use crate::ui::Spacing;

use iced::widget::{column, container, row};
use iced::{Center, Element, Fill};

use crate::app::{App, LayerId, Message};
use crate::form::{self, PhaseFailure, PhaseState, Validate};
use crate::theme;
use crate::ui::{
    Action, ActionKind, ActionState, Ctx, Field, FieldState, Modal, ModalSize, SEMIBOLD,
};
use crate::wizard::{
    Chrome, StepContent, choice_card, choice_chip, field, frame, outline, review_section,
};

use super::{DeviceMsg, DeviceWizard, TTL_CHOICES};

pub(super) const LABEL_ID: &str = "invite-device-name";
const TITLE: &str = "Connect another device";

fn nav(nav: crate::wizard::Nav) -> Message {
    DeviceMsg::Nav(nav).into()
}

fn name_step<'a>(l: Ctx, app: &'a App, w: &'a DeviceWizard) -> Element<'a, Message> {
    let p = l.pal;
    let mut col = column![l.label(
        "Create a one-time connection link, then use it on the new device.",
        Type::Body,
        p.muted
    )]
    .spacing(l.space(Spacing::Lg));
    let ready: Vec<_> = app
        .connection
        .masters
        .iter()
        .filter(|m| m.ready())
        .collect();
    if ready.len() > 1 {
        let mut cards = column![].spacing(l.space(Spacing::Sm));
        for m in ready {
            let on = w.values().master == Some(m.id);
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
        &w.values().label,
        FieldState::Editable(Box::new(|s| DeviceMsg::Label(s).into())),
    )
    .quiet()
    .id(LABEL_ID);
    let error = if w.flow.attempted() && !w.values().validate().is_empty() {
        Some(format!(
            "Enter a name of at most {} bytes",
            super::MAX_LABEL
        ))
    } else {
        None
    };
    col = col.push(field(
        l,
        "Name for the new device (optional)",
        Some("Helps you recognise the link in the list of open links."),
        error,
        label,
    ));
    let mut ttl = row![].spacing(l.space(Spacing::Sm));
    for minutes in TTL_CHOICES {
        let on = w.values().ttl_minutes == minutes;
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
        .values()
        .master
        .map_or_else(String::new, |m| app.connection.label(m));
    let name = if w.values().label.trim().is_empty() {
        String::from("(none)")
    } else {
        w.values().label.trim().to_owned()
    };
    review_section(
        l,
        "Connection link",
        &[
            ("Master", master),
            ("New device", name),
            (
                "Valid for",
                format!("{} minutes, one use", w.values().ttl_minutes),
            ),
        ],
        DeviceMsg::Nav(crate::wizard::Nav::Edit(0)).into(),
    )
}

fn link_screen<'a>(l: Ctx, w: &'a DeviceWizard) -> Element<'a, Message> {
    let p = l.pal;
    let shown = w.shown_link();
    let link: Element<'_, Message> = match shown {
        Some(link) => l.mono(link, Type::Caption, p.text).into(),
        None => l
            .label("hn-code://pair?•••• (hidden)", Type::Small, p.faint)
            .into(),
    };
    let expires = w.invite.as_ref().map_or_else(String::new, |c| {
        format!("It works once. {}.", l.clock.expiry(c.expires_at))
    });
    let mut buttons = row![].spacing(l.space(Spacing::Md));
    if !w.revealed {
        buttons = buttons.push(outline(l, "Show link", DeviceMsg::Reveal.into()));
    }
    buttons = buttons.push(outline(l, "Copy link", DeviceMsg::Copy.into()));
    column![
        l.label("Your connection link is ready", Type::Heading, p.text).font(SEMIBOLD),
        l.label(
            "On the new device, open hn-code, choose Connect to a master on another computer and paste this link.",
            Type::Body,
            p.muted
        ),
        container(link).padding(l.space(Spacing::Md)).width(Fill).style(theme::bordered(p, p.raised, l.radius(Radius::Md))),
        buttons,
        row![l.status_dot(p.amber, Control::DotLg, true), l.label("Waiting for the new device to connect…", Type::Body, p.text)]
            .spacing(l.space(Spacing::Md))
            .align_y(Center),
        l.label(expires, Type::Small, p.faint),
    ]
    .spacing(l.space(Spacing::Lg))
    .into()
}

/// The mounted invite flow and its one-time link.
pub(crate) fn view<'a>(
    app: &'a App,
    l: Ctx,
    owner: LayerId,
    w: &'a DeviceWizard,
) -> Element<'a, Message> {
    let close = nav(crate::wizard::Nav::Cancel);
    let view: Element<'a, Message> = if w.invite.is_some() {
        Modal::new(
            l,
            TITLE,
            ModalSize::Medium,
            link_screen(l, w),
            [
                Action::new(
                    "Close",
                    ActionKind::Secondary,
                    ActionState::Enabled(close.clone()),
                ),
                Action::new(
                    "Check connection",
                    ActionKind::Ghost,
                    ActionState::Enabled(DeviceMsg::Poll.into()),
                ),
            ],
            Some(close),
        )
        .into()
    } else if w.needs_resolution() {
        let details = w.submission.as_ref().map(|submission| {
            form::progress(
                l,
                submission,
                |_| "Create connection link".into(),
                PhaseFailure::wording,
            )
        });
        let mut body = column![l.label(
            "Check the open connection links before creating another one.",
            Type::Body,
            l.pal.text
        )]
        .spacing(l.space(Spacing::Md));
        if let Some(details) = details {
            body = body.push(details);
        }
        Modal::new(
            l,
            TITLE,
            ModalSize::Medium,
            body,
            [Action::new(
                "Close",
                ActionKind::Secondary,
                ActionState::Enabled(close.clone()),
            )],
            Some(close),
        )
        .into()
    } else {
        let body = if let Some(submission) = &w.submission
            && matches!(
                w.state(),
                Some(
                    PhaseState::Preparing(_)
                        | PhaseState::Waiting { .. }
                        | PhaseState::Uncertain { .. }
                        | PhaseState::Failed(_)
                )
            ) {
            let progress = form::progress(
                l,
                submission,
                |_| "Create connection link".into(),
                PhaseFailure::wording,
            );
            if matches!(w.state(), Some(PhaseState::Failed(_))) {
                StepContent::Retry(progress)
            } else {
                StepContent::Submitting(progress)
            }
        } else if w.flow.is_last() {
            StepContent::Fields(review_step(l, app, w))
        } else {
            StepContent::Fields(name_step(l, app, w))
        };
        frame(
            l,
            Chrome {
                title: TITLE,
                flow: &w.flow,
                body,
                primary: if w.flow.is_last() {
                    "Create link"
                } else {
                    "Next"
                },
                blocked: w.blocked(app).map(String::from),
                cancel: Some("Cancel"),
                back: true,
                wrap: nav,
            },
        )
    };
    view.map(move |action| Message::FormAction {
        owner,
        action: Box::new(action),
    })
}
