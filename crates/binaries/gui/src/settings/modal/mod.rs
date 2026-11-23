//! The settings modal's messages and open/close animation.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Duration;

use crate::anim::{Tween, standard};

use super::{Accent, ThemeMode, motion};

const OPEN: Duration = Duration::from_millis(200);
const CLOSE: Duration = Duration::from_millis(120);

/// Settings modal events.
#[derive(Clone, Debug)]
pub(crate) enum SettingsMsg {
    Toggle,
    Close,
    Frame,
    Theme(ThemeMode),
    Accent(Accent),
    UiFont(f32),
    CodeFont(f32),
    Sidebar(f32),
    Reduce(bool),
    Toasts(bool),
    DesktopNotify(bool),
    Reset,
}

/// The open (or closing) modal.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Modal {
    pub(crate) fade: Tween,
    closing: bool,
}

impl Modal {
    /// A modal fading in.
    pub(crate) fn opening(reduce: bool) -> Self {
        Self {
            fade: Tween::run(0.0, 1.0, motion(OPEN, reduce)),
            closing: false,
        }
    }

    /// Whether a frame subscription is needed.
    pub(crate) fn animating(&self) -> bool {
        self.fade.active() || self.closing
    }

    /// Whether it is fading out.
    pub(crate) const fn closing(&self) -> bool {
        self.closing
    }

    /// Fades back in after a close started.
    pub(crate) fn reopen(&mut self, reduce: bool) {
        self.closing = false;
        self.fade.retarget(1.0, motion(OPEN, reduce), standard);
    }

    /// Starts fading out.
    pub(crate) fn close(&mut self, reduce: bool) {
        if !self.closing {
            self.closing = true;
            self.fade.retarget(0.0, motion(CLOSE, reduce), standard);
        }
    }

    /// Whether the close animation has finished.
    pub(crate) fn finished(&self) -> bool {
        self.closing && !self.fade.active()
    }
}
