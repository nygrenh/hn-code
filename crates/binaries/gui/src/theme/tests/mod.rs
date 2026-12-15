//! Contrast of the text tokens over every surface that carries text.
use crate::prelude::*;

use iced::Color;

use crate::settings::Accent;
use crate::theme::Pal;
use crate::ui::contrast;

const SMALL_TEXT: f32 = 4.5;

fn surfaces(p: Pal) -> [(&'static str, Color); 6] {
    [
        ("bg", p.bg),
        ("sidebar", p.sidebar),
        ("surface", p.surface),
        ("raised", p.raised),
        ("hover", p.hover),
        ("code_bg", p.code_bg),
    ]
}

#[test]
fn text_tokens_reach_4_5_on_every_surface_in_both_themes() {
    for dark in [true, false] {
        let p = Pal::new(dark);
        let texts = [
            ("text", p.text),
            ("muted", p.muted),
            ("faint", p.faint),
            ("green", p.green),
            ("amber", p.amber),
            ("red", p.red),
        ];
        for (text, fg) in texts {
            for (surface, bg) in surfaces(p) {
                let ratio = contrast(fg, bg);
                assert!(
                    ratio >= SMALL_TEXT,
                    "{text} on {surface} (dark: {dark}) is {ratio:.2}:1"
                );
            }
        }
    }
}

#[test]
fn code_comments_stay_readable() {
    for dark in [true, false] {
        let p = Pal::new(dark);
        let ratio = contrast(p.comment, p.code_bg);
        assert!(
            ratio >= SMALL_TEXT,
            "comment (dark: {dark}) is {ratio:.2}:1"
        );
    }
}

#[test]
fn every_accent_reads_as_text_and_carries_its_label() {
    for dark in [true, false] {
        for accent in Accent::ALL {
            let p = Pal::themed(dark, accent);
            let label = contrast(p.accent, p.on_accent);
            assert!(
                label >= SMALL_TEXT,
                "{} label (dark: {dark}) is {label:.2}:1",
                accent.name()
            );
            let link = contrast(p.accent, p.bg);
            assert!(
                link >= 3.0,
                "{} on bg (dark: {dark}) is {link:.2}:1",
                accent.name()
            );
        }
    }
}
