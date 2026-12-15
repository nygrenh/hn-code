//! The body of each wizard step, and the small pieces they share.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::Type;

use crate::ui::Spacing;

use iced::widget::{column, row};
use iced::{Center, Color, Element};

use crate::app::{App, Message};
use crate::theme;
use crate::ui::Ctx;

use super::super::{ProfileForm, ProfilesMsg, Step};
use super::msg;

pub(super) mod connection;
mod model;
mod name;
mod provider;
mod reasoning;
mod review;
mod routing;

/// The body of `step`.
pub(super) fn body<'a>(
    app: &'a App,
    l: Ctx,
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
pub(super) fn intro<'a>(l: Ctx, text: &'a str) -> Element<'a, Message> {
    l.label(text, Type::Body, l.pal.muted).into()
}

/// A labelled checkbox.
pub(super) fn toggle<'a>(
    l: Ctx,
    label: &'a str,
    on: bool,
    send: impl Fn(bool) -> ProfilesMsg + 'a,
) -> Element<'a, Message> {
    crate::ui::switch(
        l,
        label,
        on,
        crate::ui::SwitchState::Enabled(Box::new(move |value| msg(send(value)))),
    )
}

/// A heading that opens or closes the fields under it.
pub(super) fn disclosure<'a>(
    l: Ctx,
    label: &'a str,
    open: bool,
    on: ProfilesMsg,
) -> Element<'a, Message> {
    crate::ui::Action::new(
        label,
        crate::ui::ActionKind::Ghost,
        crate::ui::ActionState::Enabled(msg(on)),
    )
    .icon(crate::icons::Icon::ChevronRight)
    .selected(open)
    .view(l)
}

/// A column of `items` with the usual gap.
pub(super) fn stack<'a>(l: Ctx, items: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    column(items).spacing(l.space(Spacing::Lg)).into()
}
