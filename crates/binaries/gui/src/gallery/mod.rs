//! Every shared component in every state, on one page: the design reference (`--gallery`).
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{column, container, row, text_editor};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::theme::{self, Extent, Type};
use crate::ui::{Ctx, Scroll, Spacing, section};

pub(crate) use logo::{Lab, LabMsg, view as logo_lab};

mod agent;
mod controls;
mod flows;
mod logo;
mod surfaces;

/// The id of the action the screenshots focus.
pub(crate) const FOCUS_ID: &str = "gallery-focus";

/// State the page's inputs need.
pub(crate) struct Gallery {
    editor: text_editor::Content,
    flows: flows::Flows,
    pub(crate) logo: Lab,
}

impl std::fmt::Debug for Gallery {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Gallery").finish_non_exhaustive()
    }
}

impl Gallery {
    pub(crate) fn new() -> Self {
        Self {
            editor: text_editor::Content::with_text("A draft that is being written"),
            flows: flows::Flows::new(),
            logo: Lab::new(),
        }
    }

    pub(crate) fn view<'a>(&'a self, ctx: Ctx) -> Element<'a, Message> {
        let page = column![
            controls::view(ctx, &self.editor),
            agent::view(ctx),
            surfaces::view(ctx),
            logo::view(&self.logo, ctx),
            self.flows.view(ctx),
        ]
        .spacing(ctx.space(Spacing::Xxl))
        .max_width(ctx.extent(Extent::Column));
        container(
            Scroll::new(
                ctx,
                container(page)
                    .center_x(Fill)
                    .padding(ctx.space(Spacing::Xl)),
            )
            .height(Fill),
        )
        .width(Fill)
        .height(Fill)
        .style(theme::flat(ctx.pal.bg))
        .into()
    }
}

/// A titled group of examples, stacked.
fn group<'a>(
    ctx: Ctx,
    title: &str,
    items: impl IntoIterator<Item = Element<'a, Message>>,
) -> Element<'a, Message> {
    section(
        ctx,
        title,
        column(items).spacing(ctx.space(Spacing::Md)).width(Fill),
    )
}

/// Examples side by side, wrapping.
fn strip<'a>(
    ctx: Ctx,
    items: impl IntoIterator<Item = Element<'a, Message>>,
) -> Element<'a, Message> {
    row(items)
        .spacing(ctx.space(Spacing::Md))
        .align_y(Center)
        .wrap()
        .into()
}

/// A named example of a type style.
fn sample<'a>(ctx: Ctx, t: Type, name: &'static str) -> Element<'a, Message> {
    ctx.label(name, t, ctx.pal.text).into()
}
