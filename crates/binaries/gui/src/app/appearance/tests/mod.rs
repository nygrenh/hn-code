//! Derived theme, fade lifetime and settings undo.
use crate::prelude::*;

use std::time::{Duration, Instant};

use crate::settings::{Accent, Settings, ThemeMode};
use crate::theme::Motion;

use super::Appearance;

fn light() -> Settings {
    Settings {
        theme: ThemeMode::Light,
        ..Settings::default()
    }
}

#[test]
fn dark_follows_the_mode_and_the_system() {
    let system = Settings {
        theme: ThemeMode::System,
        ..Settings::default()
    };
    assert!(Appearance::new(system, true).dark());
    assert!(!Appearance::new(system, false).dark());
    assert!(!Appearance::new(light(), true).dark());
}

#[test]
fn a_theme_change_fades_and_then_ends() {
    let mut appearance = Appearance::new(Settings::default(), true);
    let now = Instant::now();
    let from = appearance.pal(now);
    appearance.apply(light(), now);
    assert!(appearance.fading());
    assert_eq!(appearance.pal(now).bg, from.bg);
    let end = now + Motion::Theme.duration() + Duration::from_millis(1);
    assert_eq!(appearance.pal(end).bg, appearance.target().bg);
    appearance.step(now);
    assert!(appearance.fading());
    appearance.step(end);
    assert!(!appearance.fading());
}

#[test]
fn reduced_motion_jumps() {
    let mut appearance = Appearance::new(Settings::default(), true);
    let next = Settings {
        reduce_motion: true,
        ..light()
    };
    appearance.apply(next, Instant::now());
    assert!(!appearance.fading());
}

#[test]
fn reset_offers_undo_only_for_a_change_and_until_the_next_apply() {
    let mut appearance = Appearance::new(Settings::default(), true);
    let now = Instant::now();
    assert!(appearance.reset(now).is_none());
    let before = Settings {
        accent: Accent::Teal,
        ..Settings::default()
    };
    appearance.apply(before, now);
    assert!(appearance.reset(now).is_some());
    let (after, revision) = (appearance.settings(), appearance.revision);
    appearance.apply(after, now);
    assert!(!appearance.restore(before, after, revision, now));
    assert!(appearance.restore(before, after, appearance.revision, now));
    assert_eq!(appearance.settings(), before);
}
