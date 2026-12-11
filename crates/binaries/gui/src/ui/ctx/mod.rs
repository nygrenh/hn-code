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

impl Ctx {
    /// Replaces visual styling while retaining the current layout context.
    pub(crate) const fn with_look(self, look: Look) -> Self {
        Self { look, ..self }
    }
}

impl std::ops::Deref for Ctx {
    type Target = Look;

    fn deref(&self) -> &Self::Target {
        &self.look
    }
}
