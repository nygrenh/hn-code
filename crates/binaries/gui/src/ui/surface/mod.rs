//! Containers shared by floating and inline cards.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{Container, container};
use iced::{Border, Color, Element};

use crate::app::Message;
use crate::theme::{HAIRLINE, Radius};

use super::Ctx;

/// A bordered, rounded box.
pub(super) fn boxed<'a>(
    content: impl Into<Element<'a, Message>>,
    background: Color,
    border: Color,
    radius: f32,
) -> Container<'a, Message> {
    container(content)
        .clip(true)
        .style(move |_| container::Style {
            background: Some(background.into()),
            border: Border {
                color: border,
                width: HAIRLINE,
                radius: radius.into(),
            },
            ..container::Style::default()
        })
}

/// The body of a popover or menu.
pub(crate) fn floating<'a>(
    ctx: Ctx,
    content: impl Into<Element<'a, Message>>,
) -> Container<'a, Message> {
    boxed(
        content,
        ctx.pal.raised,
        ctx.pal.border_strong,
        ctx.radius(Radius::Lg),
    )
}
