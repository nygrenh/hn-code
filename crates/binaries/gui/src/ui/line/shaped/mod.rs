//! A line's cached shape, and what of it shows at a width.
use crate::prelude::*;

use std::borrow::Cow;

use iced::Font;
use iced::advanced::text::Paragraph as _;

use super::cut::{Span, Units};
use super::{Line, Paragraph};
use crate::fonts;

/// The whole line, shaped once per source and style.
pub(super) struct Shaped {
    pub(super) source: String,
    pub(super) font: Font,
    pub(super) pixels: f32,
    pub(super) line: f32,
    pub(super) text: String,
    pub(super) full: Paragraph,
    pub(super) ellipsis: Paragraph,
    pub(super) units: Units,
    pub(super) fit: Fit,
}

/// What shows at one width; recomputed without shaping.
pub(super) struct Fit {
    pub(super) width: f32,
    pub(super) visible: String,
    pub(super) cut: Option<Cut>,
}

/// Offsets from the left of the widget.
pub(super) struct Cut {
    /// The parts of the full line that show, and where the first one goes.
    pub(super) spans: Vec<Span>,
    pub(super) start: f32,
    pub(super) ellipsis: f32,
    pub(super) width: f32,
}

impl Line<'_> {
    pub(super) fn make_shape(&self, width: f32) -> Shaped {
        crate::perf::count(|c| c.lines_reshaped += 1);
        let text = if !self.has_text() {
            Cow::Borrowed("")
        } else if self.source.contains(['\n', '\r']) {
            Cow::Owned(self.source.replace(['\n', '\r'], " "))
        } else {
            Cow::Borrowed(self.source.as_str())
        };
        let full = fonts::single_line(&text, self.font, self.pixels, self.line);
        fonts::note_painted(&full, self.font);
        let ellipsis = fonts::ellipsis(self.font, self.pixels, self.line);
        let units = Units::new(&text, &full);
        let text = text.into_owned();
        let fit = fit(&text, &full, &ellipsis, &units, width);
        Shaped {
            source: self.source.clone(),
            font: self.font,
            pixels: self.pixels,
            line: self.line,
            text,
            full,
            ellipsis,
            units,
            fit,
        }
    }

    /// Brings the cache up to date; only a new source or style shapes.
    pub(super) fn arrange<'s>(&self, cache: &'s mut Option<Shaped>, width: f32) -> &'s Shaped {
        let cached = cache.get_or_insert_with(|| self.make_shape(width));
        if cached.source != self.source
            || cached.font != self.font
            || cached.pixels.to_bits() != self.pixels.to_bits()
            || cached.line.to_bits() != self.line.to_bits()
        {
            *cached = self.make_shape(width);
        } else if cached.fit.width.to_bits() != width.to_bits() {
            cached.fit = fit(
                &cached.text,
                &cached.full,
                &cached.ellipsis,
                &cached.units,
                width,
            );
        }
        cached
    }
}

fn fit(text: &str, full: &Paragraph, ellipsis: &Paragraph, units: &Units, width: f32) -> Fit {
    if text.is_empty() || full.min_width() <= width {
        return Fit {
            width,
            visible: text.to_owned(),
            cut: None,
        };
    }
    let dots = ellipsis.min_width();
    if dots > width || width <= 0.0 {
        let cut = Cut {
            spans: Vec::new(),
            start: 0.0,
            ellipsis: 0.0,
            width: 0.0,
        };
        return Fit {
            width,
            visible: String::new(),
            cut: Some(cut),
        };
    }
    let kept = units.keep(width - dots);
    // A right-to-left line ends on the left, so its ellipsis goes there.
    let (start, ellipsis) = if units.rtl() {
        (dots, 0.0)
    } else {
        (0.0, kept.width)
    };
    let prefix = text.get(..kept.prefix).unwrap_or_default();
    Fit {
        width,
        visible: format!("{prefix}…"),
        cut: Some(Cut {
            spans: kept.spans,
            start,
            ellipsis,
            width: dots + kept.width,
        }),
    }
}

/// The y of the first baseline.
pub(super) fn baseline(paragraph: &Paragraph) -> f32 {
    let run = paragraph.buffer().layout_runs().next();
    run.map_or(0.0, |run| run.line_y)
}
