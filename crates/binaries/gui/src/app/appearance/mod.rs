//! Preferences, the theme they resolve to and the cross-fade between themes.
use crate::prelude::*;

use std::time::Instant;

use crate::anim::{Tween, ease_in_out};
use crate::settings::{Settings, ThemeMode};
use crate::theme::{Motion, Pal};

use super::undo::Undo;

#[cfg(test)]
mod tests;
mod view;

#[derive(Clone, Copy, Debug)]
struct PalFade {
    from: Pal,
    tween: Tween,
}

#[derive(Debug)]
pub(crate) struct Appearance {
    settings: Settings,
    system_dark: bool,
    fade: Option<PalFade>,
    /// The window stays slow, so motion is off whatever the setting says.
    slowed: bool,
    /// Moves on every apply; an undo only holds while it stands still.
    revision: u64,
}

impl Appearance {
    pub(crate) const fn new(settings: Settings, system_dark: bool) -> Self {
        Self {
            settings,
            system_dark,
            fade: None,
            slowed: false,
            revision: 0,
        }
    }

    pub(crate) const fn settings(&self) -> Settings {
        self.settings
    }

    /// Whether animations are instant, by preference or because the window is slow.
    pub(crate) const fn reduce_motion(&self) -> bool {
        self.settings.reduce_motion || self.slowed
    }

    pub(crate) const fn slowed(&self) -> bool {
        self.slowed
    }

    pub(crate) fn set_slowed(&mut self, slowed: bool) {
        self.slowed = slowed;
        if slowed {
            self.fade = None;
        }
    }

    pub(crate) fn dark(&self) -> bool {
        self.settings.theme.resolve(self.system_dark)
    }

    /// Current tokens, blended while a theme change fades in.
    pub(crate) fn pal(&self, now: Instant) -> Pal {
        let target = self.target();
        self.fade.map_or(target, |fade| {
            fade.from
                .lerp(&target, fade.tween.value_at(now, ease_in_out))
        })
    }

    /// Tokens the theme is heading to.
    pub(crate) fn target(&self) -> Pal {
        Pal::themed(self.dark(), self.settings.accent)
    }

    pub(crate) const fn fading(&self) -> bool {
        self.fade.is_some()
    }

    /// Sanitises and applies `next`, fading the colours towards the result.
    pub(crate) fn apply(&mut self, next: Settings, now: Instant) {
        let from = self.pal(now);
        self.settings = next.sanitized();
        self.revision = self.revision.wrapping_add(1);
        let target = self.target();
        if self.reduce_motion() {
            self.fade = None;
        } else if from.dark != target.dark || from.accent != target.accent {
            let tween = Tween::run_at(0.0, 1.0, Motion::Theme.duration(), now);
            self.fade = Some(PalFade { from, tween });
        }
    }

    /// Flips between explicit light and dark.
    pub(crate) fn toggle_theme(&mut self, now: Instant) {
        let theme = if self.dark() {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        self.apply(
            Settings {
                theme,
                ..self.settings
            },
            now,
        );
    }

    /// Restores the defaults; returns the undo if that changed anything.
    pub(crate) fn reset(&mut self, now: Instant) -> Option<Undo> {
        let before = self.settings;
        self.apply(Settings::default(), now);
        (before != self.settings).then(|| Undo::settings(before, self.settings, self.revision))
    }

    /// Puts `before` back if nothing was applied since `after`.
    pub(crate) fn restore(
        &mut self,
        before: Settings,
        after: Settings,
        revision: u64,
        now: Instant,
    ) -> bool {
        let unchanged = self.settings == after && self.revision == revision;
        if unchanged {
            self.apply(before, now);
        }
        unchanged
    }

    /// Drops a finished fade.
    pub(crate) fn step(&mut self, now: Instant) {
        if self
            .fade
            .is_some_and(|fade| fade.tween.value_at(now, |t| t) >= 1.0)
        {
            self.fade = None;
        }
    }
}
