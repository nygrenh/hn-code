//! Settings entries and bounded numeric adjustments.
use crate::prelude::*;

use crate::theme::Control;

use crate::theme::Type;

use crate::ui::Spacing;

use iced::widget::{column, container, row};
use iced::{Center, Element, Fill, Length};

use crate::app::Message;
use crate::icons::Icon;
use crate::ui::{Action, ActionKind, ActionState, Ctx, Tip, para};

use super::super::SettingsMsg;
use super::msg;

pub(super) fn field<'a>(
    ctx: Ctx,
    name: &'a str,
    hint: &'a str,
    control: Element<'a, Message>,
) -> Element<'a, Message> {
    let labels = column![
        para(ctx, name, Type::Body, ctx.pal.text),
        para(ctx, hint, Type::Caption, ctx.pal.muted),
    ]
    .spacing(ctx.space(Spacing::Xxs))
    .width(Fill);
    row![labels, control]
        .spacing(ctx.space(Spacing::Sm))
        .align_y(Center)
        .into()
}

pub(super) fn stepper<'a>(
    ctx: Ctx,
    name: &'static str,
    value: f32,
    step: f32,
    range: (f32, f32),
    to: fn(f32) -> SettingsMsg,
) -> Element<'a, Message> {
    let change = |icon, verb, next, available, limit| {
        let state = if available {
            ActionState::Enabled(msg(to(next)))
        } else {
            ActionState::Disabled(client_present::Wording::label(limit))
        };
        Action::icon_only(
            icon,
            Tip::new(format!("{verb} {name}")),
            ActionKind::Ghost,
            state,
        )
        .view(ctx)
    };
    let shown = format!("{value:.1}").trim_end_matches(".0").to_owned();
    row![
        change(
            Icon::Minus,
            "Decrease",
            value - step,
            value - step >= range.0 - 0.01,
            "Minimum value reached"
        ),
        container(ctx.mono(shown, Type::Small, ctx.pal.text))
            .center_x(Length::Fixed(ctx.control(Control::Md))),
        change(
            Icon::Plus,
            "Increase",
            value + step,
            value + step <= range.1 + 0.01,
            "Maximum value reached"
        ),
    ]
    .align_y(Center)
    .into()
}
