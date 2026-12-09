//! Shared view inputs for one render pass.
use crate::prelude::*;

use std::time::Instant;

use iced::Size;

use super::Look;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SizeClass {
    Compact,
    Medium,
    Wide,
}

impl SizeClass {
    pub(crate) fn of(viewport: Size) -> Self {
        if viewport.width < 760.0 {
            Self::Compact
        } else if viewport.width < 1120.0 {
            Self::Medium
        } else {
            Self::Wide
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Ctx {
    pub(crate) look: Look,
    pub(crate) size: SizeClass,
    pub(crate) now: Instant,
}
