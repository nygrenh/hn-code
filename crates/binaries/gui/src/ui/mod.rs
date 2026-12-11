//! Small shared view helpers and the per-frame look.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::text;
use iced::{Color, Element, Font, Padding};

use crate::anim::dot;
use crate::app::Message;
use crate::settings::{CODE_FONT, Settings, UI_FONT};
use crate::theme::Pal;

pub(crate) use action::{
    Action, ActionKind, ActionState, Tip, TipPosition, focus_control, focus_step, icon_button,
};
#[cfg(test)]
pub(crate) use action::{focus_control_operation, focus_operation};
pub(crate) use bar::ActionBar;
#[cfg(test)]
pub(crate) use bar::BarMeasure;
pub(crate) use ctx::{Ctx, SizeClass};
pub(crate) use feedback::{Block, EmptyState, notice, toast};
pub(crate) use inputs::{
    Choice, Editor, EditorHeight, EditorState, Field, FieldState, Submit, SwitchState, choice,
    select, switch,
};
pub(crate) use line::Line;
#[cfg(test)]
pub(crate) use panel::{BODY_ID, FOOTER_ID, HEADER_ID, PANEL_ID};
pub(crate) use panel::{ListRow, Modal, ModalSize};
pub(crate) use shadow::{PANEL_RADIUS, modal_shadow, paint as paint_shadow, shadowed};
pub(crate) use structure::{Scroll, scroll, section};

mod action;
mod bar;
mod ctx;
mod feedback;
mod inputs;
mod line;
mod panel;
pub(crate) mod shadow;
mod structure;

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
        text(s)
            .size(self.ui(size))
            .color(color)
            .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
    }

    /// Monospace interface text.
    pub(crate) fn mono<'a>(
        &self,
        s: impl text::IntoFragment<'a>,
        size: f32,
        color: Color,
    ) -> text::Text<'a> {
        text(s)
            .size(self.ui(size))
            .font(MONO)
            .color(color)
            .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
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

/// Spacing tokens shared by the GUI's surface layouts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Spacing {
    Xs,
    Sm,
    Md,
    Lg,
    Xl,
}

impl Spacing {
    pub(crate) const fn pixels(self) -> f32 {
        match self {
            Self::Xs => 2.0,
            Self::Sm => 6.0,
            Self::Md => 10.0,
            Self::Lg => 16.0,
            Self::Xl => 24.0,
        }
    }
}

pub(crate) fn para<'a>(
    ctx: Ctx,
    text: impl text::IntoFragment<'a>,
    size: f32,
    color: Color,
) -> text::Text<'a> {
    ctx.label(text, size, color)
}

pub(crate) fn mono_para<'a>(
    ctx: Ctx,
    text: impl text::IntoFragment<'a>,
    size: f32,
    color: Color,
) -> text::Text<'a> {
    ctx.mono(text, size, color)
}
