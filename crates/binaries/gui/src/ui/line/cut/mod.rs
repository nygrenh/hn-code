//! Which parts of a shaped line a logical prefix covers, read from its glyph positions.
use crate::prelude::*;

use iced::advanced::graphics::text::Paragraph;
use iced::advanced::text::Paragraph as _;
use unicode_segmentation::UnicodeSegmentation;

/// Glyphs that can only be shown together: a grapheme, a ligature or overlapping ink.
struct Unit {
    left: f32,
    right: f32,
    start: usize,
    end: usize,
}

/// The units of a line, left to right.
pub(super) struct Units {
    units: Vec<Unit>,
    /// Each unit's place in reading order.
    rank: Vec<usize>,
    /// Width and end byte of every prefix in reading order.
    prefixes: Vec<(f32, usize)>,
    rtl: bool,
}

/// A horizontal range of the shaped line.
pub(super) struct Span {
    pub(super) from: f32,
    pub(super) to: f32,
}

pub(super) struct Kept {
    /// The visible parts, left to right; drawn closed up, as reshaping the prefix would.
    pub(super) spans: Vec<Span>,
    pub(super) width: f32,
    /// Length of the visible logical prefix.
    pub(super) prefix: usize,
}

impl Units {
    pub(super) fn new(value: &str, paragraph: &Paragraph) -> Self {
        let bounds: Vec<usize> = value
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .chain([value.len()])
            .collect();
        let floor = |index: usize| {
            let after = bounds.partition_point(|bound| *bound <= index);
            bounds.get(after.saturating_sub(1)).copied().unwrap_or(0)
        };
        let ceil = |index: usize| {
            let at = bounds.partition_point(|bound| *bound < index);
            bounds.get(at).copied().unwrap_or(value.len())
        };
        let run = paragraph.buffer().layout_runs().next();
        let rtl = run.as_ref().is_some_and(|run| run.rtl);
        let mut glyphs: Vec<Unit> = run
            .iter()
            .flat_map(|run| run.glyphs)
            .map(|glyph| Unit {
                left: glyph.x,
                right: glyph.x + glyph.w,
                start: floor(glyph.start),
                end: ceil(glyph.end.max(glyph.start + 1)),
            })
            .collect();
        glyphs.sort_by(|a, b| a.left.total_cmp(&b.left).then(a.right.total_cmp(&b.right)));
        let mut units: Vec<Unit> = Vec::with_capacity(glyphs.len());
        for glyph in glyphs {
            match units.last_mut() {
                Some(last)
                    if (glyph.start < last.end && last.start < glyph.end)
                        || glyph.left < last.right - 0.01 =>
                {
                    last.right = last.right.max(glyph.right);
                    last.start = last.start.min(glyph.start);
                    last.end = last.end.max(glyph.end);
                }
                _ => units.push(glyph),
            }
        }
        let mut order: Vec<usize> = (0..units.len()).collect();
        order.sort_by_key(|at| units.get(*at).map_or(0, |unit| unit.start));
        let mut rank = vec![0; units.len()];
        let mut prefixes = vec![(0.0, 0)];
        let mut width = 0.0;
        for (place, at) in order.into_iter().enumerate() {
            if let (Some(slot), Some(unit)) = (rank.get_mut(at), units.get(at)) {
                *slot = place;
                width += unit.right - unit.left;
                prefixes.push((width, unit.end));
            }
        }
        Self {
            units,
            rank,
            prefixes,
            rtl,
        }
    }

    /// The longest logical prefix no wider than `room`.
    pub(super) fn keep(&self, room: f32) -> Kept {
        let count = self
            .prefixes
            .partition_point(|(width, _)| *width <= room)
            .saturating_sub(1);
        let (width, prefix) = self.prefixes.get(count).copied().unwrap_or_default();
        let mut spans: Vec<Span> = Vec::new();
        let mut joined = false;
        for (unit, rank) in self.units.iter().zip(&self.rank) {
            let shown = *rank < count;
            if shown {
                match spans.last_mut() {
                    Some(span) if joined => span.to = unit.right,
                    _ => spans.push(Span {
                        from: unit.left,
                        to: unit.right,
                    }),
                }
            }
            joined = shown;
        }
        Kept {
            spans,
            width,
            prefix,
        }
    }

    pub(super) const fn rtl(&self) -> bool {
        self.rtl
    }
}
