#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::*;
use unicode_segmentation::UnicodeSegmentation;

mod sweep;

const SIZE: f32 = 14.0;
const HEIGHT: f32 = 1.3;

fn context() -> Ctx {
    let settings = crate::settings::Settings::default();
    Ctx {
        look: super::super::Look::new(crate::theme::Pal::new(false), &settings),
        size: super::super::SizeClass::Compact,
        now: std::time::Instant::now(),
    }
}

/// Every width from nothing to a little past the whole line.
fn widths(text: &str) -> impl Iterator<Item = f32> {
    let full = fonts::single_line(text, Font::DEFAULT, SIZE, HEIGHT).min_width();
    (0_u16..)
        .map(|step| f32::from(step) * 1.5)
        .take_while(move |width| *width < full + 3.0)
}

fn line(text: &str) -> Line<'_> {
    let mut line = Line::new(context(), text);
    line.pixels = SIZE;
    line.line = HEIGHT;
    line
}

#[test]
fn shaped_prefixes_end_at_graphemes_and_fit() {
    fonts::install();
    for text in [
        "A title with office affix waffle",
        "WW👩‍🔬e\u{301}e\u{301}\u{323}漢字WW",
        "WW שָׁלוֹם עולם WW مَرْحَبًا end",
        "שלום עולם, hello again מחר",
        "مرحبا بالعالم الجميل",
    ] {
        let line = line(text);
        let mut cache = None;
        let mut clipped = 0;
        let mut shown = 0.0;
        for width in widths(text) {
            let shaped = line.arrange(&mut cache, width);
            let Some(cut) = &shaped.fit.cut else {
                assert_eq!(shaped.fit.visible, text);
                continue;
            };
            clipped += 1;
            assert!(cut.width <= width, "{text} at {width}");
            assert!(cut.width >= shown, "{text} shrank at {width}");
            shown = cut.width;
            let visible = &shaped.fit.visible;
            let prefix = visible.strip_suffix('…').unwrap_or(visible);
            assert!(text.starts_with(prefix));
            assert!(
                prefix.len() == text.len()
                    || prefix.is_empty()
                    || text.grapheme_indices(true).any(|(i, _)| i == prefix.len()),
                "{text}: {prefix}"
            );
        }
        assert!(clipped > 1, "{text}");
    }
}

/// Shaping each candidate with its ellipsis, as a reference.
fn reshaped(text: &str, width: f32) -> String {
    let fits =
        |value: &str| fonts::single_line(value, Font::DEFAULT, SIZE, HEIGHT).min_width() <= width;
    if fits(text) {
        return text.to_owned();
    }
    if !fits("…") {
        return String::new();
    }
    text.grapheme_indices(true)
        .filter_map(|(end, _)| text.get(..end))
        .map(|prefix| format!("{prefix}…"))
        .take_while(|candidate| fits(candidate))
        .last()
        .unwrap_or_default()
}

#[test]
fn cuts_match_reshaping_each_prefix() {
    fonts::install();
    for text in [
        "A title that is far too wide: AVATAR, To. Wo, 1/2 kerned",
        "crates/binaries/gui/src/ui/line/mod.rs",
        "cafe\u{301} — naïve 漢字テキスト 👩‍🔬 done",
        "WW שָׁלוֹם עולם WW then the end",
    ] {
        let line = line(text);
        let mut cache = None;
        for width in widths(text) {
            let visible = &line.arrange(&mut cache, width).fit.visible;
            assert_eq!(*visible, reshaped(text, width), "{width}");
        }
    }
}

#[test]
fn a_ligature_shows_whole_or_not_at_all() {
    fonts::install();
    let line = line("fi fi fi fi fi fi");
    let mut cache = None;
    for width in widths("fi fi fi fi fi fi") {
        let visible = &line.arrange(&mut cache, width).fit.visible;
        assert!(!visible.ends_with("f…"), "{visible}");
    }
}

#[test]
fn an_embedded_right_to_left_phrase_keeps_its_first_letters() {
    fonts::install();
    let text = "WW שלום עולם WW";
    let line = line(text);
    let mut cache = None;
    let shaped = line.arrange(&mut cache, 60.0);
    let cut = shaped.fit.cut.as_ref().expect("truncated");
    // The Latin start stays put and the phrase's start comes from its right side.
    let [latin, hebrew] = cut.spans.as_slice() else {
        panic!("two spans");
    };
    assert!(latin.from.abs() < f32::EPSILON);
    assert!(hebrew.from > latin.to);
}

#[test]
fn a_right_to_left_line_is_cut_on_the_left() {
    fonts::install();
    let text = "שלום עולם וכל מי שגר בו";
    let line = line(text);
    let mut cache = None;
    let shaped = line.arrange(&mut cache, 60.0);
    let glyphs = shaped
        .full
        .buffer()
        .layout_runs()
        .flat_map(|run| run.glyphs);
    assert!(glyphs.into_iter().all(|glyph| glyph.x.is_finite()));
    let cut = shaped.fit.cut.as_ref().expect("truncated");
    assert!(cut.ellipsis.abs() < f32::EPSILON && cut.start > 0.0);
    let [span] = cut.spans.as_slice() else {
        panic!("one span");
    };
    let end = shaped.full.min_width();
    assert!((span.to - end).abs() < 0.01, "the line's start stays");
    assert!(shaped.fit.visible.starts_with("שלום"));
}

#[test]
fn whitespace_preserves_line_height_without_a_tooltip() {
    fonts::install();
    let line = Line::new(context(), "  \t\r\n  ");
    assert!(line.tip.is_none());
    let shaped = line.make_shape(25.0);
    assert!(shaped.fit.cut.is_none());
    assert!(shaped.fit.visible.is_empty());
    assert!(line.pixels > 0.0);
}
