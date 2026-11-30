//! Measuring, cutting and wrapping text.
use crate::prelude::*;

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Display width in terminal cells.
pub(crate) fn width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// Cuts `text` to `max` cells, ending in an ellipsis when something was cut.
pub(crate) fn fit(text: &str, max: usize) -> String {
    if width(text) <= max {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let cell = c.width().unwrap_or(0);
        if used + cell + 1 > max {
            break;
        }
        used += cell;
        out.push(c);
    }
    if max > 0 {
        out.push('\u{2026}');
    }
    out
}

/// `text` padded with spaces (or right-aligned) to exactly `cells` columns.
pub(crate) fn pad(text: &str, cells: usize, right: bool) -> String {
    let text = fit(text, cells);
    let fill = " ".repeat(cells.saturating_sub(width(&text)));
    if right {
        format!("{fill}{text}")
    } else {
        format!("{text}{fill}")
    }
}

/// Greedy word wrap to `max` cells; over-long words are cut.
pub(crate) fn wrap(text: &str, max: usize) -> Vec<String> {
    let max = max.max(1);
    let mut rows = Vec::new();
    for paragraph in text.split('\n') {
        let mut row = String::new();
        for word in paragraph.split_whitespace() {
            let word = fit(word, max);
            let needed = if row.is_empty() { 0 } else { 1 } + width(&word);
            if !row.is_empty() && width(&row) + needed > max {
                rows.push(std::mem::take(&mut row));
            }
            if !row.is_empty() {
                row.push(' ');
            }
            row.push_str(&word);
        }
        rows.push(row);
    }
    rows
}

/// Rows of `text` wrapped to `max`, each as a styled line with `indent` spaces.
pub(crate) fn wrapped_lines(text: &str, max: usize, indent: usize, style: Style) -> Vec<Line> {
    wrap(text, max.saturating_sub(indent))
        .into_iter()
        .map(|row| Line::styled(&format!("{}{row}", " ".repeat(indent)), style))
        .collect()
}

/// First visible item so that `cursor` is inside a window of `size` items.
pub(crate) const fn window_start(cursor: usize, size: usize) -> usize {
    let size = if size == 0 { 1 } else { size };
    (cursor + 1).saturating_sub(size)
}
