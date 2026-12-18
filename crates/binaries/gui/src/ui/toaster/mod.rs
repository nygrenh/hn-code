//! The floating card lane: cards anchored bottom right over the content, never in its layout.
use crate::prelude::*;

use iced::widget::{column, container, opaque};
use iced::{Element, Fill, Length, alignment};

use crate::app::Message;
use crate::theme::{Control, Extent};

use super::{Ctx, Spacing};

/// `cards`, oldest first, above an optional `chip`, in a lane over the whole window;
/// `None` when empty. Only the cards and the chip take pointer input.
pub(crate) fn toaster<'a>(
    ctx: Ctx,
    cards: impl IntoIterator<Item = Element<'a, Message>>,
    chip: Option<Element<'a, Message>>,
) -> Option<Element<'a, Message>> {
    let cards: Vec<_> = chip.into_iter().chain(cards).collect();
    if cards.is_empty() {
        return None;
    }
    let lane = column(
        cards
            .into_iter()
            .map(|card| opaque(container(card).width(Length::Fixed(ctx.extent(Extent::Toast))))),
    )
    .spacing(ctx.space(Spacing::Xs))
    .align_x(alignment::Horizontal::Right);
    let inset = ctx.space(Spacing::Md);
    Some(
        container(lane)
            .width(Fill)
            .height(Fill)
            .align_x(alignment::Horizontal::Right)
            .align_y(alignment::Vertical::Bottom)
            .padding(iced::Padding {
                top: inset,
                right: inset,
                bottom: inset + ctx.control(Control::Sm),
                left: inset,
            })
            .into(),
    )
}
