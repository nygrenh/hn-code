//! A folder or file in a list: its name, and what is known about it.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{column, row};
use iced::{Center, Color, Element, Length};

use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::theme::{Control, IconSize, Radius, Type};

use super::pressable::{Face, Pressable};
use super::{ActionState, Ctx, Line, Spacing};

pub(crate) struct FileRow {
    pub(crate) name: String,
    pub(crate) facts: String,
    pub(crate) icon: Icon,
    pub(crate) state: ActionState,
}

impl FileRow {
    /// The height of every row, whatever it holds.
    pub(crate) fn height(ctx: Ctx) -> f32 {
        if ctx.compact {
            let line = |t: Type| ctx.text_size(t) * t.style().line;
            line(Type::Body) + line(Type::Small) + 2.0 * ctx.space(Spacing::Sm)
        } else {
            ctx.control(Control::Lg)
        }
    }

    pub(crate) fn view<'a>(self, ctx: Ctx) -> Element<'a, Message> {
        let p = ctx.pal;
        let color = if matches!(self.state, ActionState::Enabled(_)) {
            p.text
        } else {
            p.muted
        };
        let name = Line::new(ctx, self.name.clone())
            .color(color)
            .width(Length::Fill);
        let facts = Line::new(ctx, self.facts).size(Type::Small).color(p.muted);
        let lead = icon(self.icon, ctx.icon_size(IconSize::Md), p.muted);
        let content = if ctx.compact {
            row![lead, column![name, facts]]
        } else {
            row![lead, name, facts]
        };
        Pressable {
            label: self.name,
            state: self.state,
            face: Face {
                background: None,
                hover: p.hover,
                border: Color::TRANSPARENT,
                radius: ctx.radius(Radius::Sm),
                under: p.surface,
            },
            width: Length::Fill,
            padding: iced::padding::horizontal(ctx.space(Spacing::Sm)),
        }
        .view(
            ctx,
            content
                .spacing(ctx.space(Spacing::Sm))
                .height(Length::Fill)
                .align_y(Center),
        )
    }
}
