//! Characters no font has a glyph for, which draw as boxes.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::cell::RefCell;
use std::collections::HashSet;

use iced::Font;
use iced::advanced::text::Paragraph as _;
use iced::font::Family;

use crate::theme::Type;

use super::{Paragraph, single_line};

/// Distinct characters remembered as checked; later new ones go unchecked.
const MAX_CHECKED: usize = 8_192;
/// The most shaped in one check, which holds the font lock the UI thread also takes.
const MAX_BATCH: usize = 256;

thread_local! {
    static PAINTED: RefCell<HashSet<Family>> = RefCell::default();
}

/// Counts the boxes in `paragraph` and logs the first of each family.
fn note(paragraph: &Paragraph, font: Font, logged: &mut HashSet<Family>) {
    let mut boxes = paragraph.buffer().layout_runs().flat_map(|run| {
        let missing = run.glyphs.iter().filter(|glyph| glyph.glyph_id == 0);
        missing
            .filter_map(move |glyph| run.text.get(glyph.start..)?.chars().next())
            .filter(|c| !c.is_whitespace() && !c.is_control())
    });
    let Some(first) = boxes.next() else {
        return;
    };
    let count = 1 + u64::try_from(boxes.count()).unwrap_or(u64::MAX - 1);
    crate::perf::count(|c| c.missing_glyphs = c.missing_glyphs.saturating_add(count));
    if logged.insert(font.family) {
        tracing::debug!(
            family = ?font.family,
            codepoint = %format_args!("U+{:04X}", u32::from(first)),
            count,
            "no font has a glyph, drawing a box"
        );
    }
}

/// Notes the boxes of a paragraph this thread paints.
pub(crate) fn note_painted(paragraph: &Paragraph, font: Font) {
    PAINTED.with_borrow_mut(|logged| note(paragraph, font, logged));
}

/// Checks text that widgets outside this module shape, each character once.
#[derive(Debug, Default)]
pub(crate) struct Coverage {
    checked: HashSet<char>,
    logged: HashSet<Family>,
}

impl Coverage {
    pub(crate) fn check(&mut self, chars: impl IntoIterator<Item = char>) {
        let mut batch = String::new();
        let mut shaped = 0;
        for c in chars {
            if shaped == MAX_BATCH || self.checked.len() == MAX_CHECKED {
                break;
            }
            if !c.is_ascii() && self.checked.insert(c) {
                batch.extend([c, ' ']);
                shaped += 1;
            }
        }
        if batch.is_empty() {
            return;
        }
        let style = Type::Body.style();
        let paragraph = single_line(&batch, Font::DEFAULT, style.size, style.line);
        note(&paragraph, Font::DEFAULT, &mut self.logged);
    }
}
