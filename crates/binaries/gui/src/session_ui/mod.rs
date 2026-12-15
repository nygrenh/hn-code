//! Per-session view state and the scroll-follow rule. Pure.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::Spacing;

/// Distance from the bottom (px) that still counts as "at the end".
pub(crate) const NEAR: f32 = Spacing::Xs.base() + Spacing::Xs.base();

/// Whether the transcript keeps following new content after a scroll report.
/// Growing content never unfollows; only moving up does, and reaching the end re-follows.
pub(crate) fn follow_after(follow: bool, prev: f32, off: f32, max: f32) -> bool {
    if max - off <= NEAR {
        true
    } else if off < prev - 0.5 {
        false
    } else {
        follow
    }
}

/// What a session remembers while another one is shown.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SessionUi {
    pub(crate) draft: String,
    pub(crate) scroll: f32,
    pub(crate) follow: bool,
}

impl Default for SessionUi {
    fn default() -> Self {
        Self {
            draft: String::new(),
            scroll: 0.0,
            follow: true,
        }
    }
}

impl SessionUi {
    /// Replaces the remembered state.
    pub(crate) fn save(&mut self, draft: String, scroll: f32, follow: bool) {
        *self = Self {
            draft,
            scroll,
            follow,
        };
    }
}
