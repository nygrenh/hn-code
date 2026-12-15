//! A row of colour choices, each a sample beside its name.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{container, row};
use iced::{Center, Color, Element, Length};

use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::theme::{self, Control, IconSize, Radius, Type};

use super::pressable::{Face, Pressable};
use super::{ActionState, Ctx, Line, Spacing};

/// One colour choice.
pub(crate) struct Swatch {
    pub(crate) label: String,
    pub(crate) color: Color,
    /// The colour of the check drawn on the sample while chosen.
    pub(crate) on: Color,
    pub(crate) state: ActionState,
}

/// `entries` as wrapping samples; the one at `selected` is marked and outlined.
pub(crate) fn swatches<'a>(
    ctx: Ctx,
    entries: impl IntoIterator<Item = Swatch>,
    selected: Option<usize>,
) -> Element<'a, Message> {
    row(entries
        .into_iter()
        .enumerate()
        .map(|(index, entry)| one(ctx, entry, selected == Some(index))))
    .spacing(ctx.space(Spacing::Xs))
    .wrap()
    .into()
}

fn one<'a>(ctx: Ctx, entry: Swatch, chosen: bool) -> Element<'a, Message> {
    let p = ctx.pal;
    let size = ctx.control(Control::Swatch);
    let mut sample = container(iced::widget::Space::new())
        .width(size)
        .height(size)
        .center(size);
    if chosen {
        sample = container(icon(Icon::Check, ctx.icon_size(IconSize::Xs), entry.on))
            .width(size)
            .height(size)
            .center(size);
    }
    let sample = sample.style(theme::pill(entry.color, size / 2.0));
    let content = row![
        sample,
        Line::new(ctx, entry.label.clone()).size(Type::Small)
    ]
    .spacing(ctx.space(Spacing::Sm))
    .align_y(Center);
    Pressable {
        label: entry.label,
        state: entry.state,
        face: Face {
            background: chosen.then_some(p.active),
            hover: p.hover,
            border: if chosen { p.border } else { Color::TRANSPARENT },
            radius: ctx.radius(Radius::Sm),
            under: p.surface,
        },
        width: Length::Shrink,
        padding: [ctx.space(Spacing::Xs), ctx.space(Spacing::Sm)].into(),
    }
    .view(ctx, content)
}
