//! Theme tokens and the cross-fade between themes.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Instant;

use iced::Theme;

use crate::anim::ease_in_out;
use crate::settings;
use crate::theme::Pal;
use crate::ui::Look;

use super::App;

impl App {
    /// Current tokens, blended mid-transition when the theme just changed.
    pub(crate) fn pal(&self) -> Pal {
        let target = self.pal_target();
        if self.theme_start.is_some() {
            self.pal_from.lerp(&target, ease_in_out(self.theme_t))
        } else {
            target
        }
    }

    /// Tokens the theme is heading to.
    pub(crate) fn pal_target(&self) -> Pal {
        Pal::themed(self.dark, self.settings.accent)
    }

    /// Colours plus the size and motion knobs.
    pub(crate) fn look(&self) -> Look {
        let mut look = Look::new(self.pal(), &self.settings);
        look.clock = self
            .clock
            .sample_at(client_state::re_exports::Timestamp::now().ok());
        look
    }

    /// Blends from `from` to the current tokens, or jumps when motion is reduced.
    pub(crate) fn start_theme_fade(&mut self, from: Pal) {
        if self.settings.reduce_motion {
            self.theme_start = None;
            self.theme_t = 1.0;
        } else {
            self.pal_from = from;
            self.theme_start = Some(Instant::now());
            self.theme_t = 0.0;
        }
    }

    /// Advances the theme fade; returns whether it is still running.
    pub(crate) fn step_theme_fade(&mut self, now: Instant) -> bool {
        let Some(start) = self.theme_start else {
            return false;
        };
        let len = settings::motion(
            std::time::Duration::from_millis(300),
            self.settings.reduce_motion,
        );
        let t = now.saturating_duration_since(start).as_secs_f32() / len.as_secs_f32().max(1e-3);
        if t >= 1.0 {
            self.theme_start = None;
            self.theme_t = 1.0;
            false
        } else {
            self.theme_t = t;
            true
        }
    }

    pub(super) fn theme(&self) -> Theme {
        self.pal().theme()
    }
}
