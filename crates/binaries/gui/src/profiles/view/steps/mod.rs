//! The body of each wizard step, and the small pieces they share.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{button, checkbox, column, row};
use iced::{Center, Color, Element};

use crate::anim::chevron;
use crate::app::{App, Message};
use crate::theme;
use crate::ui::Look;

use super::super::{ProfileForm, ProfilesMsg, Step};
use super::msg;

mod connection;
mod model;
mod name;
mod provider;
mod reasoning;
mod review;
mod routing;

/// The body of `step`.
pub(super) fn body<'a>(
    app: &'a App,
    l: Look,
    form: &'a ProfileForm,
    step: Step,
) -> Element<'a, Message> {
    match step {
        Step::Provider => provider::body(app, l, form),
        Step::Connection => connection::body(app, l, form),
        Step::Model => model::body(app, l, form),
        Step::Reasoning => reasoning::body(app, l, form),
        Step::Routing => routing::body(app, l, form),
        Step::Name => name::body(app, l, form),
        Step::Review => review::body(app, l, form),
    }
}

/// The question a step asks, in one sentence.
pub(super) fn intro<'a>(l: Look, text: &'a str) -> Element<'a, Message> {
    l.label(text, 13.0, l.pal.muted).into()
}

/// A labelled checkbox.
pub(super) fn toggle<'a>(
    l: Look,
    label: &'a str,
    on: bool,
    send: impl Fn(bool) -> ProfilesMsg + 'a,
) -> Element<'a, Message> {
    checkbox(on)
        .label(label)
        .text_size(l.ui(12.5))
        .on_toggle(move |v| msg(send(v)))
        .into()
}

/// A heading that opens or closes the fields under it.
pub(super) fn disclosure<'a>(
    l: Look,
    label: &'a str,
    open: bool,
    on: ProfilesMsg,
) -> Element<'a, Message> {
    let p = l.pal;
    let head = button(
        row![
            chevron(13.0, p.faint, open, l.reduce),
            l.label(label, 12.5, p.text)
        ]
        .spacing(6)
        .align_y(Center),
    )
    .padding([3, 4])
    .style(theme::ghost(p, false, theme::R_SM))
    .on_press(msg(on));
    l.fx(head, Color::TRANSPARENT, p.hover, theme::R_SM)
}

/// A column of `items` with the usual gap.
pub(super) fn stack<'a>(items: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    column(items).spacing(14).into()
}
