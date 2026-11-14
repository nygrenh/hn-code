//! Preferences model.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::HashSet;
use std::time::Duration;

use crate::settings::{Accent, Settings, ThemeMode, motion};

#[test]
fn defaults_match_the_original_look() {
    let s = Settings::default();
    assert_eq!(
        (s.ui_font, s.code_font, s.sidebar_width),
        (13.0, 12.5, 264.0)
    );
    assert_eq!(
        (s.accent, s.theme, s.reduce_motion),
        (Accent::Indigo, ThemeMode::System, false)
    );
    assert_eq!(Accent::Indigo.hex(true).0, 0x8f98ff);
    assert_eq!(Accent::Indigo.hex(false).0, 0x4f5bdb);
}

#[test]
fn out_of_range_values_are_clamped() {
    let s = Settings {
        ui_font: 999.0,
        sidebar_width: 1.0,
        ..Settings::default()
    }
    .sanitized();
    assert_eq!((s.ui_font, s.sidebar_width), (17.0, 200.0));
}

#[test]
fn non_finite_values_reset() {
    let s = Settings {
        ui_font: f32::NAN,
        code_font: f32::INFINITY,
        ..Settings::default()
    }
    .sanitized();
    assert_eq!((s.ui_font, s.code_font), (13.0, 12.5));
}

#[test]
fn accents_are_distinct_and_contrast_flips_with_mode() {
    for dark in [true, false] {
        let hexes: HashSet<_> = Accent::ALL.iter().map(|a| a.hex(dark).0).collect();
        assert_eq!(hexes.len(), Accent::ALL.len());
    }
    assert_eq!(Accent::Teal.hex(false).1, 0xffffff);
    assert_eq!(Accent::Teal.hex(true).1, 0x101018);
}

#[test]
fn theme_mode_resolves() {
    assert!(ThemeMode::System.resolve(true) && !ThemeMode::System.resolve(false));
    assert!(!ThemeMode::Light.resolve(true) && ThemeMode::Dark.resolve(false));
}

#[test]
fn reduced_motion_makes_animations_instant() {
    let d = Duration::from_millis(300);
    assert_eq!(motion(d, false), d);
    assert!(motion(d, true) < Duration::from_millis(5));
}
