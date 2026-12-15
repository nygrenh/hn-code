//! A floating list of choices, for popovers.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{column, container};
use iced::{Element, Length};

use crate::app::Message;
use crate::theme::{Extent, Type};

use super::surface::floating;
use super::{ChoiceRow, Ctx, Line, SEMIBOLD, Spacing};

pub(crate) struct Menu<'a> {
    width: Extent,
    title: Option<String>,
    rows: Vec<ChoiceRow>,
    footer: Option<Element<'a, Message>>,
}

impl<'a> Menu<'a> {
    pub(crate) fn new(width: Extent, rows: impl IntoIterator<Item = ChoiceRow>) -> Self {
        Self {
            width,
            title: None,
            rows: rows.into_iter().collect(),
            footer: None,
        }
    }

    pub(crate) fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Links or buttons under the choices.
    pub(crate) fn footer(mut self, footer: impl Into<Element<'a, Message>>) -> Self {
        self.footer = Some(footer.into());
        self
    }

    pub(crate) fn view(self, ctx: Ctx) -> Element<'a, Message> {
        let mut body = column![].spacing(ctx.space(Spacing::Xxs));
        if let Some(title) = self.title {
            body = body.push(
                container(Line::new(ctx, title).size(Type::Body).font(SEMIBOLD))
                    .padding(ctx.space(Spacing::Sm)),
            );
        }
        for row in self.rows {
            body = body.push(row.view(ctx));
        }
        if let Some(footer) = self.footer {
            body = body.push(
                container(footer)
                    .width(Length::Fill)
                    .padding(ctx.space(Spacing::Sm)),
            );
        }
        floating(
            ctx,
            container(body)
                .padding(ctx.space(Spacing::Sm))
                .width(ctx.extent(self.width)),
        )
        .into()
    }
}
