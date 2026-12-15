//! The product name as a quiet wordmark.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{container, row};
use iced::{Center, Element};

use crate::anim::dot;
use crate::app::Message;
use crate::theme::{self, Control, Radius, Type};

use super::{Ctx, SEMIBOLD, Spacing};

/// Which drawing of the name to use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wordmark {
    /// Spaced monospace letters with an accent hyphen.
    Hyphen,
    /// Soft sans name with an accent dot for the hyphen.
    Dot,
    /// Accent monogram tile followed by the name.
    Tile,
}

impl Wordmark {
    pub(crate) fn view<'a>(self, ctx: Ctx) -> Element<'a, Message> {
        let p = ctx.pal;
        let gap = ctx.space(Spacing::Xxs);
        match self {
            Self::Hyphen => {
                let glyphs = "hn-code".chars().map(|c| {
                    let color = if c == '-' { p.accent } else { p.muted };
                    ctx.mono(c.to_string(), Type::Small, color).into()
                });
                row(glyphs).spacing(gap).align_y(Center).into()
            }
            Self::Dot => row![
                ctx.label("hn", Type::Body, p.text).font(SEMIBOLD),
                container(dot(ctx.control(Control::Dot), p.accent))
                    .padding(iced::padding::horizontal(gap)),
                ctx.label("code", Type::Body, p.muted).font(SEMIBOLD),
            ]
            .align_y(Center)
            .into(),
            Self::Tile => {
                let tile = container(ctx.mono("hn", Type::Caption, p.accent))
                    .padding([gap, ctx.space(Spacing::Xs)])
                    .style(theme::pill(p.active, ctx.radius(Radius::Sm)));
                row![tile, ctx.mono("code", Type::Small, p.muted)]
                    .spacing(ctx.space(Spacing::Xs))
                    .align_y(Center)
                    .into()
            }
        }
    }
}
