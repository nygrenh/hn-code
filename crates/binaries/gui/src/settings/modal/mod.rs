//! The settings modal's messages and open/close animation.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Duration;

use crate::anim::{Tween, standard};

use super::{Accent, ThemeMode};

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
            fade: if reduce {
                Tween::at(1.0)
            } else {
                Tween::run(0.0, 1.0, OPEN)
            },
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
        if reduce {
            self.fade = Tween::at(1.0);
        } else {
            self.fade.retarget(1.0, OPEN, standard);
        }
    }

    /// Starts fading out.
    pub(crate) fn close(&mut self, reduce: bool) {
        if !self.closing {
            self.closing = true;
            if reduce {
                self.fade = Tween::at(0.0);
            } else {
                self.fade.retarget(0.0, CLOSE, standard);
            }
        }
    }

    /// Whether the close animation has finished.
    pub(crate) fn finished(&self) -> bool {
        self.closing && !self.fade.active()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn reduced_motion_settings_are_opaque_on_the_first_frame() {
        let frame = Instant::now();
        let mut modal = Modal::opening(true);
        assert!((modal.fade.value_at(frame, standard) - 1.0).abs() < f32::EPSILON);
        assert!(!modal.animating());

        modal.close(false);
        modal.reopen(true);
        assert!((modal.fade.value_at(frame, standard) - 1.0).abs() < f32::EPSILON);
        assert!(!modal.animating());
    }
}
