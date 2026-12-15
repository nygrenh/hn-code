//! Shared scroll and section structure.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::advanced::widget::Id;
use iced::widget::{column, container, scrollable};
use iced::{Element, Length};

use crate::app::Message;

use super::{Ctx, Line, MEDIUM, Spacing};
use crate::theme::Type;

pub(crate) struct Scroll<'a> {
    ctx: Ctx,
    body: Element<'a, Message>,
    id: Option<Id>,
    on_scroll: Option<Box<dyn Fn(scrollable::Viewport) -> Message + 'a>>,
    height: Length,
    cap: Option<f32>,
    gutter: bool,
}

impl<'a> Scroll<'a> {
    pub(crate) fn new(ctx: Ctx, body: impl Into<Element<'a, Message>>) -> Self {
        Self {
            ctx,
            body: body.into(),
            id: None,
            on_scroll: None,
            height: Length::Shrink,
            cap: None,
            gutter: false,
        }
    }

    pub(crate) fn id(mut self, id: impl Into<Id>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub(crate) fn on_scroll(
        mut self,
        on_scroll: impl Fn(scrollable::Viewport) -> Message + 'a,
    ) -> Self {
        self.on_scroll = Some(Box::new(on_scroll));
        self
    }

    pub(crate) const fn height(mut self, height: Length) -> Self {
        self.height = height;
        self
    }

    /// Keeps the scrollbar beside the content instead of over it.
    pub(crate) const fn gutter(mut self) -> Self {
        self.gutter = true;
        self
    }

    pub(crate) const fn max_height(mut self, height: f32) -> Self {
        self.cap = Some(height);
        self
    }
}

impl<'a> From<Scroll<'a>> for Element<'a, Message> {
    #[expect(
        clippy::disallowed_methods,
        reason = "implements the shared scroll surface"
    )]
    fn from(scroll: Scroll<'a>) -> Self {
        let mut content = scrollable(scroll.body)
            .width(Length::Fill)
            .height(scroll.height)
            .style(crate::theme::scrollbar(scroll.ctx.pal));
        if scroll.gutter {
            let bar = scrollable::Scrollbar::new().spacing(scroll.ctx.space(Spacing::Xs));
            content = content.direction(scrollable::Direction::Vertical(bar));
        }
        if let Some(id) = scroll.id {
            content = content.id(id);
        }
        if let Some(message) = scroll.on_scroll {
            content = content.on_scroll(message);
        }
        match scroll.cap {
            Some(cap) => container(content).max_height(cap).into(),
            None => content.into(),
        }
    }
}

pub(crate) fn section<'a>(
    ctx: Ctx,
    heading: &str,
    body: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    column![
        Line::new(ctx, heading).font(MEDIUM).size(Type::Prose),
        body.into()
    ]
    .spacing(ctx.space(Spacing::Md))
    .width(Length::Fill)
    .into()
}
