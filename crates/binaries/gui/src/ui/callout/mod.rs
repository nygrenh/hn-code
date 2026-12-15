//! A tinted box that states something the reader should not miss.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{column, row};
use iced::{Element, Length};

use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::theme::{IconSize, Radius, Type};

use super::surface::boxed;
use super::{Action, Ctx, SEMIBOLD, Spacing, Tone, para};

pub(crate) struct Callout {
    tone: Tone,
    title: String,
    body: Option<String>,
    icon: Option<Icon>,
    actions: Vec<Action>,
}

impl Callout {
    pub(crate) fn new(tone: Tone, title: impl Into<String>) -> Self {
        Self {
            tone,
            title: title.into(),
            body: None,
            icon: None,
            actions: Vec::new(),
        }
    }

    pub(crate) fn body(mut self, body: impl Into<String>) -> Self {
        self.body = Some(body.into());
        self
    }

    pub(crate) const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub(crate) fn actions(mut self, actions: impl IntoIterator<Item = Action>) -> Self {
        self.actions = actions.into_iter().collect();
        self
    }

    pub(crate) fn view<'a>(self, ctx: Ctx) -> Element<'a, Message> {
        let p = ctx.pal;
        let color = self.tone.color(p);
        let mut text = column![para(ctx, self.title, Type::Prose, p.text).font(SEMIBOLD)]
            .spacing(ctx.space(Spacing::Xs))
            .width(Length::Fill);
        if let Some(body) = self.body {
            text = text.push(para(ctx, body, Type::Body, p.text));
        }
        if !self.actions.is_empty() {
            text = text.push(
                row(self.actions.into_iter().map(|a| a.view(ctx)))
                    .spacing(ctx.space(Spacing::Sm))
                    .wrap(),
            );
        }
        let mut body = row![].spacing(ctx.space(Spacing::Md));
        if let Some(i) = self.icon {
            body = body.push(icon(i, ctx.icon_size(IconSize::Lg), color));
        }
        boxed(
            body.push(text),
            self.tone.tint(p),
            color,
            ctx.radius(Radius::Lg),
        )
        .padding([ctx.space(Spacing::Md), ctx.space(Spacing::Lg)])
        .width(Length::Fill)
        .into()
    }
}
