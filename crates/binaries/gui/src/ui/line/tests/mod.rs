#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::*;

#[test]
fn shaped_prefixes_end_at_graphemes_and_fit() {
    let font = Font::with_name("Fira Sans");
    let unit = shape("W", font, 14.0, 1.3).min_width();
    assert!(unit > 0.0, "Fira Sans must be available to test shaping");
    let text = "WW👩‍🔬e\u{301}漢字שלוםWW";
    let full = shape(text, font, 14.0, 1.3).min_width();
    assert!(full > unit);
    let mut clipped = 0;
    for step in 1_u16..=20 {
        let width = full * f32::from(step) / 20.0;
        let (visible, paragraph, truncated) = fit(text, font, 14.0, 1.3, width);
        assert!(paragraph.min_width() <= width);
        if truncated {
            clipped += 1;
            let prefix = visible.strip_suffix('…').unwrap_or(&visible);
            assert!(text.starts_with(prefix));
            assert!(
                prefix.is_empty() || text.grapheme_indices(true).any(|(i, _)| i == prefix.len())
            );
        }
    }
    assert!(clipped > 1);
    assert_eq!(fit(text, font, 14.0, 1.3, full).0, text);
}

#[test]
fn whitespace_preserves_line_height_without_a_tooltip() {
    let settings = crate::settings::Settings::default();
    let ctx = Ctx {
        look: super::super::Look::new(crate::theme::Pal::new(false), &settings),
        size: super::super::SizeClass::Compact,
        now: std::time::Instant::now(),
    };
    let line = Line::new(ctx, "  \t\r\n  ");
    assert!(line.tip.is_none());
    let shaped = line.make_shape(25.0);
    assert!(!shaped.truncated);
    assert!(shaped.prefix.is_empty());
    assert!(line.pixels > 0.0);
}
