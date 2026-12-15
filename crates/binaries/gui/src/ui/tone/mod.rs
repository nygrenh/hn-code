//! What a surface says about its content, as a colour.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::Color;

use crate::theme::{Pal, alpha};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Tone {
    #[default]
    Neutral,
    /// Blue, so it does not read as selection or a link.
    Info,
    Success,
    Warning,
    Danger,
}

impl Tone {
    pub(crate) fn color(self, p: Pal) -> Color {
        match self {
            Self::Neutral => p.muted,
            Self::Info => p.func,
            Self::Success => p.green,
            Self::Warning => p.amber,
            Self::Danger => p.red,
        }
    }

    /// A faint wash of the colour for backgrounds.
    pub(crate) fn tint(self, p: Pal) -> Color {
        alpha(self.color(p), if p.dark { 0.10 } else { 0.08 })
    }
}
