//! Small shared view helpers and the per-frame look.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

pub(crate) use ctx::{Ctx, SizeClass};

use iced::widget::{button, container, row, text, tooltip};
use iced::{Center, Color, Element, Font, Length, Padding};

use crate::anim::{backdrop, dot};
use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::settings::{CODE_FONT, Settings, UI_FONT};
use crate::theme::{self, Pal};

pub(crate) use shadow::{PANEL_RADIUS, modal_shadow, paint as paint_shadow, shadowed};

mod ctx;
pub(crate) mod shadow;

/// Monospace face.
pub(crate) const MONO: Font = Font::MONOSPACE;
/// Semibold default face.
pub(crate) const SEMIBOLD: Font = Font {
    weight: iced::font::Weight::Semibold,
    ..Font::DEFAULT
};
/// Medium default face.
pub(crate) const MEDIUM: Font = Font {
    weight: iced::font::Weight::Medium,
    ..Font::DEFAULT
};

/// Colours and the style knobs views read: replaces process-wide settings.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Look {
    /// Colour tokens, mid-transition when the theme just changed.
    pub(crate) pal: Pal,
    pub(crate) clock: crate::connection::Clock,
    ui_scale: f32,
    code_scale: f32,
    /// Whether animations are effectively instant.
    pub(crate) reduce: bool,
}

impl Look {
    /// The look of `pal` with `settings`' sizes and motion.
    pub(crate) fn new(pal: Pal, settings: &Settings) -> Self {
        Self {
            pal,
            clock: crate::connection::Clock::default(),
            ui_scale: settings.ui_font / UI_FONT,
            code_scale: settings.code_font / CODE_FONT,
            reduce: settings.reduce_motion,
        }
    }

    /// The same look with every colour faded to `a`.
    pub(crate) fn faded(self, a: f32) -> Self {
        Self {
            pal: self.pal.fade(a),
            ..self
        }
    }

    /// A UI text size scaled by the font setting.
    pub(crate) fn ui(&self, size: f32) -> f32 {
        size * self.ui_scale
    }

    /// A code text size scaled by the code font setting.
    pub(crate) fn code(&self, size: f32) -> f32 {
        size * self.code_scale
    }

    /// Interface text.
    pub(crate) fn label<'a>(
        &self,
        s: impl text::IntoFragment<'a>,
        size: f32,
        color: Color,
    ) -> text::Text<'a> {
        text(s).size(self.ui(size)).color(color)
    }

    /// Monospace interface text.
    pub(crate) fn mono<'a>(
        &self,
        s: impl text::IntoFragment<'a>,
        size: f32,
        color: Color,
    ) -> text::Text<'a> {
        text(s).size(self.ui(size)).font(MONO).color(color)
    }

    /// Fades a hover (and optional selected) background in behind `content`.
    pub(crate) fn fx<'a>(
        &self,
        content: impl Into<Element<'a, Message>>,
        base: Color,
        hover: Color,
        radius: f32,
    ) -> Element<'a, Message> {
        backdrop(content, base, hover, radius, self.reduce).into()
    }

    /// Square icon-only button.
    pub(crate) fn icon_btn<'a>(
        &self,
        i: Icon,
        size: f32,
        on: bool,
        msg: Message,
    ) -> Element<'a, Message> {
        let p = self.pal;
        let color = if on { p.text } else { p.muted };
        let btn = button(container(icon(i, size, color)).center(Length::Fill))
            .width(size + 14.0)
            .height(size + 14.0)
            .padding(0)
            .style(theme::ghost(p, on, theme::R_SM))
            .on_press(msg);
        let base = if on { p.active } else { Color::TRANSPARENT };
        self.fx(btn, base, if on { p.active } else { p.hover }, theme::R_SM)
    }

    /// Wraps `content` in a tooltip with an optional shortcut hint.
    pub(crate) fn tip<'a>(
        &self,
        content: impl Into<Element<'a, Message>>,
        name: impl text::IntoFragment<'a>,
        shortcut: Option<&'a str>,
        pos: tooltip::Position,
    ) -> Element<'a, Message> {
        let p = self.pal;
        let mut r = row![self.label(name, 12.0, p.text)]
            .spacing(8)
            .align_y(Center);
        if let Some(s) = shortcut {
            r = r.push(self.mono(s, 11.0, p.faint));
        }
        tooltip(
            content,
            shadowed(
                container(r).padding([4, 8]).style(theme::tooltip(p)),
                theme::tooltip_shadow(),
                theme::R_SM,
            ),
            pos,
        )
        .gap(6)
        .snap_within_viewport(true)
        .into()
    }

    /// A status dot that breathes when `pulse` is set.
    pub(crate) fn status_dot<'a>(
        &self,
        color: Color,
        size: f32,
        pulse: bool,
    ) -> Element<'a, Message> {
        dot(size, color).pulse(pulse, self.reduce).into()
    }
}

/// Padding from four sides.
pub(crate) const fn pad(top: f32, right: f32, bottom: f32, left: f32) -> Padding {
    Padding {
        top,
        right,
        bottom,
        left,
    }
}
