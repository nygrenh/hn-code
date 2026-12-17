//! The per-frame look: colours, scaled tokens and text.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::text;
use iced::{Color, Element, Font, Shadow};

use crate::anim::dot;
use crate::app::Message;
use crate::settings::{CODE_FONT, Settings, UI_FONT};
use crate::theme::{Control, Elevation, Extent, IconSize, Pal, Radius, Spacing, Type};

use super::{MONO, SizeClass};

/// Colours and the style knobs views read: replaces process-wide settings.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Look {
    /// Colour tokens, mid-transition when the theme just changed.
    pub(crate) pal: Pal,
    pub(crate) clock: crate::connection::Clock,
    ui_scale: f32,
    code_scale: f32,
    pub(super) compact: bool,
    /// Height of the window; bounds what a modal may claim.
    pub(super) viewport_height: f32,
    viewport_width: f32,
    /// Whether animations are effectively instant.
    pub(crate) reduce: bool,
    /// Whether the window has focus; endless animations stand still without it.
    focused: bool,
}

impl Look {
    /// The look of `pal` with `settings`' sizes and motion.
    pub(crate) fn new(pal: Pal, settings: &Settings) -> Self {
        Self {
            pal,
            clock: crate::connection::Clock::default(),
            ui_scale: settings.ui_font / UI_FONT,
            code_scale: settings.code_font / CODE_FONT,
            compact: false,
            viewport_height: f32::INFINITY,
            viewport_width: f32::INFINITY,
            reduce: settings.reduce_motion,
            focused: true,
        }
    }

    /// The same look with every colour faded to `a`.
    pub(crate) fn faded(self, a: f32) -> Self {
        Self {
            pal: self.pal.fade(a),
            ..self
        }
    }

    /// The same look in a window of `viewport`.
    pub(crate) fn sized(self, viewport: iced::Size) -> Self {
        Self {
            compact: SizeClass::of(viewport) == SizeClass::Compact,
            viewport_height: viewport.height,
            viewport_width: viewport.width,
            ..self
        }
    }

    /// The same look in a window that has focus or not.
    pub(crate) fn focused(self, focused: bool) -> Self {
        Self { focused, ..self }
    }

    /// The window's size.
    pub(crate) fn window(&self) -> iced::Size {
        iced::Size::new(self.viewport_width, self.viewport_height)
    }

    /// A layout dimension; grows half as fast as text, and not at all in compact windows.
    pub(super) fn scaled(&self, size: f32) -> f32 {
        let scale = if self.compact {
            self.ui_scale.min(1.0)
        } else {
            1.0 + (self.ui_scale - 1.0) * 0.5
        };
        size * scale
    }

    pub(crate) fn space(&self, s: Spacing) -> f32 {
        self.scaled(s.base())
    }

    pub(crate) fn radius(&self, r: Radius) -> f32 {
        self.scaled(r.base())
    }

    pub(crate) fn icon_size(&self, s: IconSize) -> f32 {
        self.scaled(s.base())
    }

    /// Dots follow the text; rows keep their height until a line of text needs more.
    pub(crate) fn control(&self, c: Control) -> f32 {
        match c {
            Control::Dot | Control::DotLg | Control::Swatch => self.scaled(c.base()),
            Control::Sm | Control::Md | Control::Lg => {
                let body = Type::Body.style();
                c.base()
                    .max(body.size * body.line * self.ui_scale + 2.0 * Spacing::Xxs.base())
            }
        }
    }

    /// Widths follow the text so the line length stays readable.
    pub(crate) fn extent(&self, e: Extent) -> f32 {
        e.base() * self.ui_scale
    }

    pub(crate) fn elevation(&self, e: Elevation) -> Shadow {
        e.shadow(self.pal.dark)
    }

    /// The scaled size of a text style; [`Type::Code`] follows the code font.
    pub(crate) fn text_size(&self, t: Type) -> f32 {
        let scale = if t == Type::Code {
            self.code_scale
        } else {
            self.ui_scale
        };
        t.style().size * scale
    }

    /// Interface text.
    pub(crate) fn label<'a>(
        &self,
        s: impl text::IntoFragment<'a>,
        t: Type,
        color: Color,
    ) -> text::Text<'a> {
        self.styled(s, t, Font::DEFAULT, color)
    }

    /// Monospace interface text.
    pub(crate) fn mono<'a>(
        &self,
        s: impl text::IntoFragment<'a>,
        t: Type,
        color: Color,
    ) -> text::Text<'a> {
        self.styled(s, t, MONO, color)
    }

    fn styled<'a>(
        &self,
        s: impl text::IntoFragment<'a>,
        t: Type,
        font: Font,
        color: Color,
    ) -> text::Text<'a> {
        let style = t.style();
        text(s)
            .size(self.text_size(t))
            .line_height(style.line)
            .font(Font {
                weight: style.weight,
                ..font
            })
            .color(color)
            .wrapping(text::Wrapping::WordOrGlyph)
    }

    /// A status dot that breathes when `pulse` is set.
    pub(crate) fn status_dot<'a>(
        &self,
        color: Color,
        size: Control,
        pulse: bool,
    ) -> Element<'a, Message> {
        dot(self.control(size), color)
            .pulse(pulse, self.reduce || !self.focused)
            .into()
    }
}
