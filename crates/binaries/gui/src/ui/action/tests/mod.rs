#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::settings::Accent;
use crate::theme::Pal;

use super::{action_foreground, contrast, focus_color};

#[test]
fn action_palette_keeps_text_and_focus_readable() {
    for dark in [false, true] {
        for accent in Accent::ALL {
            let pal = Pal::themed(dark, accent);
            let foreground = action_foreground(pal.accent, pal.on_accent);
            assert!(
                contrast(pal.accent, foreground) >= 4.5,
                "{} primary text",
                accent.name()
            );
            assert!(
                contrast(pal.accent, focus_color(pal.accent, foreground)) >= 3.0,
                "{} primary focus",
                accent.name()
            );
            for (name, background) in [
                ("window", pal.bg),
                ("sidebar", pal.sidebar),
                ("panel", pal.surface),
                ("raised control", pal.raised),
                ("hovered control", pal.hover),
                ("active control", pal.active),
                ("code block", pal.code_bg),
            ] {
                for (role, color) in [
                    ("body text", pal.text),
                    ("muted text", pal.muted),
                    ("secondary text and placeholders", pal.faint),
                ] {
                    assert!(
                        contrast(background, color) >= 4.5,
                        "{} {role} on {name} (dark: {dark})",
                        accent.name()
                    );
                }
                assert!(
                    contrast(background, focus_color(background, pal.accent)) >= 3.0,
                    "{} focus on {name} (dark: {dark})",
                    accent.name()
                );
            }
            for background in [pal.surface, pal.raised, pal.hover, pal.active] {
                assert!(
                    contrast(background, pal.red) >= 3.0,
                    "{} danger action outline (dark: {dark})",
                    accent.name()
                );
            }
            for (role, color) in [
                ("validation error", pal.red),
                ("warning status", pal.amber),
                ("ready status", pal.green),
            ] {
                for background in [pal.bg, pal.surface] {
                    assert!(
                        contrast(background, color) >= 4.5,
                        "{} {role} text (dark: {dark})",
                        accent.name()
                    );
                }
            }
        }
    }
}
