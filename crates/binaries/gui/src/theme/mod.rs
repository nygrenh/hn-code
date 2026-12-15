//! Design tokens; widget styles live in `styles`.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::{Color, Theme};

use crate::anim::mix;
use crate::settings::Accent;

pub(crate) use styles::*;
pub(crate) use tokens::*;

mod styles;
#[cfg(test)]
mod tests;
mod tokens;

/// A colour from 0xRRGGBB.
pub(crate) const fn hex(c: u32) -> Color {
    Color::from_rgb(
        ((c >> 16) & 0xff) as f32 / 255.0,
        ((c >> 8) & 0xff) as f32 / 255.0,
        (c & 0xff) as f32 / 255.0,
    )
}

/// `c` with opacity `a`.
pub(crate) fn alpha(c: Color, a: f32) -> Color {
    Color { a, ..c }
}

/// Semantic colour tokens for one mode.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Pal {
    pub(crate) dark: bool,
    pub(crate) bg: Color,
    pub(crate) sidebar: Color,
    pub(crate) surface: Color,
    pub(crate) raised: Color,
    pub(crate) hover: Color,
    pub(crate) active: Color,
    pub(crate) border: Color,
    pub(crate) border_strong: Color,
    pub(crate) text: Color,
    pub(crate) muted: Color,
    pub(crate) faint: Color,
    pub(crate) accent: Color,
    pub(crate) on_accent: Color,
    pub(crate) green: Color,
    pub(crate) amber: Color,
    pub(crate) red: Color,
    pub(crate) code_bg: Color,
    pub(crate) kw: Color,
    pub(crate) string: Color,
    pub(crate) comment: Color,
    pub(crate) number: Color,
    pub(crate) ty: Color,
    pub(crate) func: Color,
}

impl Pal {
    /// Tokens for a mode with the default accent.
    pub(crate) fn new(dark: bool) -> Self {
        if dark {
            Self {
                dark,
                bg: hex(0x131316),
                sidebar: hex(0x0f0f12),
                surface: hex(0x1a1a1e),
                raised: hex(0x212126),
                hover: hex(0x1f1f24),
                active: hex(0x2a2a31),
                border: hex(0x2a2a30),
                border_strong: hex(0x3c3c45),
                text: hex(0xe6e6ea),
                muted: hex(0x9a9aa7),
                faint: hex(0x9696a3),
                accent: hex(0x8f98ff),
                on_accent: hex(0x101018),
                green: hex(0x5fd38d),
                amber: hex(0xe5b567),
                red: hex(0xf07178),
                code_bg: hex(0x16161a),
                kw: hex(0xc4a7ff),
                string: hex(0x9fd29a),
                comment: hex(0x7d8596),
                number: hex(0xf0a874),
                ty: hex(0x6fd0c5),
                func: hex(0x8fb4ff),
            }
        } else {
            Self {
                dark,
                bg: hex(0xffffff),
                sidebar: hex(0xf6f6f8),
                surface: hex(0xfafafb),
                raised: hex(0xf1f1f4),
                hover: hex(0xf0f0f3),
                active: hex(0xe7e7ec),
                border: hex(0xe4e4e9),
                border_strong: hex(0xcfcfd7),
                text: hex(0x1c1c21),
                muted: hex(0x5f5f6c),
                faint: hex(0x656572),
                accent: hex(0x4f5bdb),
                on_accent: hex(0xffffff),
                green: hex(0x167640),
                amber: hex(0x8c5c17),
                red: hex(0xbe323d),
                code_bg: hex(0xf5f5f8),
                kw: hex(0x8250df),
                string: hex(0x2f7d32),
                comment: hex(0x697080),
                number: hex(0xc2570c),
                ty: hex(0x0f766e),
                func: hex(0x2563eb),
            }
        }
    }

    /// Tokens for a mode with the user's accent.
    pub(crate) fn themed(dark: bool, accent: Accent) -> Self {
        let (a, on) = accent.hex(dark);
        Self {
            accent: hex(a),
            on_accent: hex(on),
            ..Self::new(dark)
        }
    }

    /// The iced theme built from these tokens.
    pub(crate) fn theme(&self) -> Theme {
        Theme::custom(
            if self.dark { "Dark" } else { "Light" },
            iced::theme::Palette {
                background: self.bg,
                text: self.text,
                primary: self.accent,
                success: self.green,
                warning: self.amber,
                danger: self.red,
            },
        )
    }

    /// Blends every token towards `to`, for theme transitions.
    pub(crate) fn lerp(&self, to: &Pal, t: f32) -> Pal {
        Pal {
            dark: to.dark,
            bg: mix(self.bg, to.bg, t),
            sidebar: mix(self.sidebar, to.sidebar, t),
            surface: mix(self.surface, to.surface, t),
            raised: mix(self.raised, to.raised, t),
            hover: mix(self.hover, to.hover, t),
            active: mix(self.active, to.active, t),
            border: mix(self.border, to.border, t),
            border_strong: mix(self.border_strong, to.border_strong, t),
            text: mix(self.text, to.text, t),
            muted: mix(self.muted, to.muted, t),
            faint: mix(self.faint, to.faint, t),
            accent: mix(self.accent, to.accent, t),
            on_accent: mix(self.on_accent, to.on_accent, t),
            green: mix(self.green, to.green, t),
            amber: mix(self.amber, to.amber, t),
            red: mix(self.red, to.red, t),
            code_bg: mix(self.code_bg, to.code_bg, t),
            kw: mix(self.kw, to.kw, t),
            string: mix(self.string, to.string, t),
            comment: mix(self.comment, to.comment, t),
            number: mix(self.number, to.number, t),
            ty: mix(self.ty, to.ty, t),
            func: mix(self.func, to.func, t),
        }
    }

    /// Scales every token's opacity, for fading whole views.
    pub(crate) fn fade(&self, a: f32) -> Pal {
        let f = |c: Color| alpha(c, c.a * a);
        Pal {
            dark: self.dark,
            bg: f(self.bg),
            sidebar: f(self.sidebar),
            surface: f(self.surface),
            raised: f(self.raised),
            hover: f(self.hover),
            active: f(self.active),
            border: f(self.border),
            border_strong: f(self.border_strong),
            text: f(self.text),
            muted: f(self.muted),
            faint: f(self.faint),
            accent: f(self.accent),
            on_accent: f(self.on_accent),
            green: f(self.green),
            amber: f(self.amber),
            red: f(self.red),
            code_bg: f(self.code_bg),
            kw: f(self.kw),
            string: f(self.string),
            comment: f(self.comment),
            number: f(self.number),
            ty: f(self.ty),
            func: f(self.func),
        }
    }

    /// The dimming behind a modal, faded with the tokens; dark enough in light mode too.
    pub(crate) fn scrim(&self) -> Color {
        alpha(
            Color::BLACK,
            self.bg.a * if self.dark { 0.55 } else { 0.32 },
        )
    }

    /// A faint accent wash.
    pub(crate) fn accent_soft(&self) -> Color {
        alpha(self.accent, if self.dark { 0.14 } else { 0.10 })
    }
}
