//! Spacing, type, radius, elevation, motion and size tokens at the default font size.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Duration;

use iced::font::Weight;
use iced::{Color, Shadow, Vector};

/// Default interface font size.
pub(crate) const UI_FONT: f32 = 13.0;
/// Default code font size.
pub(crate) const CODE_FONT: f32 = 12.5;
/// Hairline borders and dividers; not scaled.
pub(crate) const HAIRLINE: f32 = 1.0;
/// Share of the usual transcript overscan built while the window is slow.
pub(crate) const SLOW_OVERSCAN: f32 = 0.5;
/// Most of the conversation pane that a question in place of the message field may take.
pub(crate) const QUESTION_SHARE: f32 = 0.75;
/// Average glyph width as a share of the text size.
pub(crate) const GLYPH_ADVANCE: f32 = 0.5;
/// Width of the keyboard focus ring; not scaled.
pub(crate) const FOCUS_WIDTH: f32 = 2.0;

/// Gaps and padding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Spacing {
    Xxs,
    Xs,
    Sm,
    Md,
    Lg,
    Xl,
    Xxl,
}

impl Spacing {
    pub(crate) const fn base(self) -> f32 {
        match self {
            Self::Xxs => 2.0,
            Self::Xs => 4.0,
            Self::Sm => 6.0,
            Self::Md => 10.0,
            Self::Lg => 16.0,
            Self::Xl => 24.0,
            Self::Xxl => 32.0,
        }
    }
}

/// Corner radii.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Radius {
    Xs,
    Sm,
    Md,
    Lg,
    Xl,
    Xxl,
    Full,
}

impl Radius {
    pub(crate) const fn base(self) -> f32 {
        match self {
            Self::Xs => 4.0,
            Self::Sm => 6.0,
            Self::Md => 8.0,
            Self::Lg => 10.0,
            Self::Xl => 14.0,
            Self::Xxl => 16.0,
            Self::Full => 100.0,
        }
    }
}

/// The type scale.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Type {
    Micro,
    Caption,
    Small,
    Body,
    Prose,
    Subhead,
    Heading,
    Title,
    Display,
    /// Monospace blocks; follows the code font size.
    Code,
}

/// Size, weight and relative line height of a [`Type`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct TextStyle {
    pub(crate) size: f32,
    pub(crate) weight: Weight,
    pub(crate) line: f32,
}

impl Type {
    pub(crate) const fn style(self) -> TextStyle {
        let (size, weight, line) = match self {
            Self::Micro => (10.5, Weight::Normal, 1.3),
            Self::Caption => (11.5, Weight::Normal, 1.3),
            Self::Small => (12.5, Weight::Normal, 1.3),
            Self::Body => (13.0, Weight::Normal, 1.3),
            Self::Prose => (14.0, Weight::Normal, 1.5),
            Self::Subhead => (15.0, Weight::Semibold, 1.3),
            Self::Heading => (17.0, Weight::Semibold, 1.3),
            Self::Title => (20.0, Weight::Semibold, 1.25),
            Self::Display => (26.0, Weight::Semibold, 1.2),
            Self::Code => (12.5, Weight::Normal, 1.5),
        };
        TextStyle { size, weight, line }
    }
}

/// Icon edge lengths.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum IconSize {
    Xs,
    Sm,
    Md,
    Lg,
    Xl,
}

impl IconSize {
    pub(crate) const fn base(self) -> f32 {
        match self {
            Self::Xs => 12.0,
            Self::Sm => 14.0,
            Self::Md => 16.0,
            Self::Lg => 18.0,
            Self::Xl => 22.0,
        }
    }
}

/// Control and row heights, and dot diameters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Control {
    Dot,
    DotLg,
    /// A colour sample in a picker.
    Swatch,
    Sm,
    Md,
    Lg,
}

impl Control {
    pub(crate) const fn base(self) -> f32 {
        match self {
            Self::Dot => 6.0,
            Self::DotLg => 8.0,
            Self::Swatch => 18.0,
            Self::Sm => 26.0,
            Self::Md => 34.0,
            Self::Lg => 44.0,
        }
    }
}

/// Widths that bound readable or floating content.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Extent {
    Tooltip,
    Menu,
    Popover,
    Column,
    /// The narrowest room for composer chips that keeps their short labels.
    ChipLabels,
    /// The room that also fits the long permission label.
    PermissionLabel,
    /// The narrowest composer toolbar that also fits the connection line.
    ComposerStatus,
    Sidebar,
    /// The name column of a two-column summary.
    Label,
    /// The bullet or number column of a list.
    Marker,
    /// Width added per extra digit of a list number.
    MarkerDigit,
    /// The width of a floating notification card.
    Toast,
    PaletteList,
    PaletteListCompact,
}

impl Extent {
    pub(crate) const fn base(self) -> f32 {
        match self {
            Self::Tooltip => 280.0,
            Self::Menu => 300.0,
            Self::Popover => 380.0,
            Self::Column => 760.0,
            Self::ChipLabels => 420.0,
            Self::PermissionLabel => 600.0,
            Self::ComposerStatus => 680.0,
            Self::Sidebar => 264.0,
            Self::Label => 130.0,
            Self::Marker => 18.0,
            Self::MarkerDigit => 8.0,
            Self::Toast => 360.0,
            Self::PaletteList => 372.0,
            Self::PaletteListCompact => 180.0,
        }
    }
}

/// How far a surface floats; each maps to a shadow.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Elevation {
    Tip,
    Raised,
    Overlay,
    /// A pane carried by the pointer.
    Lifted,
    Modal,
}

impl Elevation {
    pub(crate) fn shadow(self, dark: bool) -> Shadow {
        let (alpha, offset, blur) = match self {
            Self::Tip => (0.3, 2.0, 8.0),
            Self::Raised => (if dark { 0.35 } else { 0.07 }, 4.0, 18.0),
            Self::Overlay => (if dark { 0.45 } else { 0.12 }, 8.0, 28.0),
            Self::Lifted => (0.5, 14.0, 34.0),
            Self::Modal => (if dark { 0.6 } else { 0.3 }, 18.0, 48.0),
        };
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, alpha),
            offset: Vector::new(0.0, offset),
            blur_radius: blur,
        }
    }
}

/// Transition lengths.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Motion {
    /// Dismissals.
    Quick,
    /// Small fades.
    Fast,
    /// Surfaces appearing and switching.
    Base,
    /// The theme cross-fade.
    Theme,
}

impl Motion {
    /// Frame interval of endless ambient animations: slow enough to cost little.
    pub(crate) const AMBIENT_FRAME: Duration = Duration::from_millis(50);

    pub(crate) const fn duration(self) -> Duration {
        Duration::from_millis(match self {
            Self::Quick => 110,
            Self::Fast => 120,
            Self::Base => 200,
            Self::Theme => 300,
        })
    }
}
