//! The model's reasoning: one quiet line, or all of it when opened.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::font::Style;
use iced::widget::row;
use iced::{Color, Element, Font, Length};

use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::theme::{IconSize, Radius, Type};

use super::pressable::{Face, Pressable};
use super::{ActionState, Ctx, Line, Spacing, para};

pub(crate) struct Thought {
    text: String,
    open: bool,
    toggle: Message,
}

impl Thought {
    pub(crate) fn new(text: impl Into<String>, open: bool, toggle: Message) -> Self {
        Self {
            text: text.into(),
            open,
            toggle,
        }
    }

    pub(crate) fn view<'a>(self, ctx: Ctx) -> Element<'a, Message> {
        let p = ctx.pal;
        let italic = Font {
            style: Style::Italic,
            ..Font::DEFAULT
        };
        let body: Element<'a, Message> = if self.open {
            para(ctx, self.text, Type::Small, p.muted)
                .font(italic)
                .width(Length::Fill)
                .into()
        } else {
            let first = self.text.lines().find(|line| !line.trim().is_empty());
            Line::new(ctx, first.unwrap_or_default().trim())
                .font(italic)
                .size(Type::Small)
                .color(p.muted)
                .width(Length::Fill)
                .into()
        };
        let content = row![icon(Icon::Bulb, ctx.icon_size(IconSize::Sm), p.muted), body]
            .spacing(ctx.space(Spacing::Md));
        Pressable {
            label: "Thought".to_owned(),
            state: ActionState::Enabled(self.toggle),
            face: Face {
                background: None,
                hover: p.hover,
                border: Color::TRANSPARENT,
                radius: ctx.radius(Radius::Sm),
                under: p.bg,
            },
            width: Length::Fill,
            padding: ctx.space(Spacing::Xs).into(),
        }
        .view(ctx, content)
    }
}
