//! Compact composer chips and static badges.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{container, row};
use iced::{Center, Color, Element, Length};

use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::theme::{self, IconSize, Radius, Type};

use super::pressable::{Face, Pressable};
use super::{ActionState, Ctx, Line, Spacing, Tone};

/// A small value with a choice behind it, such as the model or the mode.
pub(crate) struct Chip {
    label: String,
    state: ActionState,
    icon: Option<Icon>,
    tone: Tone,
    open: Option<bool>,
}

impl Chip {
    pub(crate) fn new(label: impl Into<String>, state: ActionState) -> Self {
        Self {
            label: label.into(),
            state,
            icon: None,
            tone: Tone::Neutral,
            open: None,
        }
    }

    pub(crate) const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Tints the chip when its value needs attention.
    pub(crate) const fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    /// Shows a chevron; `open` while its menu is up.
    pub(crate) const fn menu(mut self, open: bool) -> Self {
        self.open = Some(open);
        self
    }

    pub(crate) fn view<'a>(self, ctx: Ctx) -> Element<'a, Message> {
        let p = ctx.pal;
        let enabled = matches!(self.state, ActionState::Enabled(_));
        let color = if !enabled {
            p.faint
        } else if self.tone == Tone::Neutral {
            p.muted
        } else {
            self.tone.color(p)
        };
        let size = ctx.icon_size(IconSize::Xs);
        let mut content = row![].spacing(ctx.space(Spacing::Sm)).align_y(Center);
        if let Some(i) = self.icon {
            content = content.push(icon(i, ctx.icon_size(IconSize::Sm), color));
        }
        content = content.push(
            Line::new(ctx, self.label.clone())
                .size(Type::Small)
                .color(color),
        );
        if self.open.is_some() {
            content = content.push(icon(Icon::ChevronDown, size, color));
        }
        let background = match (self.open, self.tone) {
            (Some(true), _) => Some(p.active),
            (_, Tone::Neutral) => None,
            (_, tone) => Some(tone.tint(p)),
        };
        Pressable {
            label: self.label,
            state: self.state,
            face: Face {
                background,
                hover: p.hover,
                border: Color::TRANSPARENT,
                radius: ctx.radius(Radius::Sm),
                under: p.surface,
            },
            width: Length::Shrink,
            padding: [ctx.space(Spacing::Xs), ctx.space(Spacing::Sm)].into(),
        }
        .view(ctx, content)
    }
}

/// A static tag such as a count or a state.
pub(crate) fn badge<'a>(ctx: Ctx, label: impl Into<String>, tone: Tone) -> Element<'a, Message> {
    let p = ctx.pal;
    let background = if tone == Tone::Neutral {
        p.active
    } else {
        tone.tint(p)
    };
    let color = if tone == Tone::Neutral {
        p.text
    } else {
        tone.color(p)
    };
    container(Line::new(ctx, label).size(Type::Caption).color(color))
        .padding([ctx.space(Spacing::Xxs), ctx.space(Spacing::Sm)])
        .style(theme::pill(background, ctx.radius(Radius::Sm)))
        .into()
}
