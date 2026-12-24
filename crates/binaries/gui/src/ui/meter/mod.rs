//! How full something is: a small ring, always with its number, that opens the details.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{row, svg};
use iced::{Center, Color, Element, Length};

use crate::app::Message;
use crate::theme::{IconSize, Radius, Type};

use super::pressable::{Face, Pressable};
use super::{ActionState, Ctx, Line, Spacing, Tone};

pub(crate) struct Meter {
    figure: String,
    label: String,
    press: Message,
    percent: Option<u16>,
    mark: Option<&'static str>,
    tone: Tone,
    open: bool,
    old: bool,
}

impl Meter {
    /// `figure` is the number shown and `label` the whole statement, for a screen reader.
    pub(crate) fn new(figure: impl Into<String>, label: impl Into<String>, press: Message) -> Self {
        Self {
            figure: figure.into(),
            label: label.into(),
            press,
            percent: None,
            mark: None,
            tone: Tone::Neutral,
            open: false,
            old: false,
        }
    }

    /// Draws the ring; without a share there is only the number.
    pub(crate) const fn percent(mut self, percent: Option<u16>) -> Self {
        self.percent = percent;
        self
    }

    /// Follows the number, so that the colour never stands alone.
    pub(crate) const fn mark(mut self, mark: Option<&'static str>, tone: Tone) -> Self {
        self.mark = mark;
        self.tone = tone;
        self
    }

    pub(crate) const fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// Dims a number that a newer one is about to replace.
    pub(crate) const fn old(mut self, old: bool) -> Self {
        self.old = old;
        self
    }

    pub(crate) fn view<'a>(self, ctx: Ctx) -> Element<'a, Message> {
        let p = ctx.pal;
        let color = match self.tone {
            _ if self.old => p.faint,
            Tone::Neutral => p.muted,
            tone => tone.color(p),
        };
        let size = ctx.icon_size(IconSize::Md);
        let ring = self.percent.map(|percent| {
            svg(svg::Handle::from_memory(ring(percent).into_bytes()))
                .width(Length::Fixed(size))
                .height(Length::Fixed(size))
                .style(move |_, _| svg::Style { color: Some(color) })
        });
        let text = match self.mark {
            Some(mark) => format!("{} {mark}", self.figure),
            None => self.figure,
        };
        let content = row![ring, Line::new(ctx, text).size(Type::Small).color(color)]
            .spacing(ctx.space(Spacing::Xs))
            .align_y(Center);
        let background = match self.tone {
            _ if self.open => Some(p.active),
            Tone::Neutral => None,
            tone => Some(tone.tint(p)),
        };
        Pressable {
            label: self.label,
            state: ActionState::Enabled(self.press),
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

/// A faint circle with the share drawn over it from the top; a filled one when full.
fn ring(percent: u16) -> String {
    let percent = percent.min(100);
    let fill = if percent == 100 { "black" } else { "none" };
    let share = if percent == 0 {
        String::new()
    } else {
        format!(
            r#"<circle cx="12" cy="12" r="9" fill="{fill}" stroke="black" stroke-width="4" stroke-dasharray="{} 100" transform="rotate(-90 12 12)"/>"#,
            f32::from(percent) * CIRCUMFERENCE / 100.0
        )
    };
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" fill="none" stroke="black" stroke-opacity="0.25" stroke-width="4"/>{share}</svg>"#
    )
}

/// Of the ring's circle, in the units of its view box.
const CIRCUMFERENCE: f32 = 18.0 * std::f32::consts::PI;
