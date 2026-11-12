//! Layout of the redrawn bottom region: streaming tail, status, composer.
use crate::prelude::*;

use crate::composer::Composer;

/// One laid-out live region.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LiveFrame {
    rows: Vec<Row>,
    cursor: Option<(usize, usize)>,
}

impl LiveFrame {
    /// The rows, top first; never more than the terminal height minus one.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The input cursor as row and column within the frame, if shown.
    pub const fn cursor(&self) -> Option<(usize, usize)> {
        self.cursor
    }
}

/// Lays out the live region: the transcript's non-final tail (clipped to its
/// newest rows), an optional status line, and the composer.
///
/// The region is at most `rows - 1` tall (one row on a one-row terminal), so it
/// never scrolls its own rows into scrollback. The composer keeps at least one
/// row, the status line comes next, and the tail gets what is left.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LiveRegion {
    status: Option<String>,
}

impl LiveRegion {
    /// No status line.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets or clears the status line.
    pub fn set_status(&mut self, status: Option<String>) {
        self.status = status;
    }

    /// The status line.
    pub fn status(&self) -> Option<&str> {
        self.status.as_deref()
    }

    /// Rows left for the transcript tail at `size`.
    pub fn tail_budget(&self, size: TermSize, composer: &Composer) -> usize {
        let (composer_rows, status_rows) = self.fixed_rows(size, composer);
        size.max_live_rows()
            .saturating_sub(composer_rows)
            .saturating_sub(status_rows)
    }

    /// Lays out `tail`, the status line and `composer` at `size`.
    pub fn layout(&self, size: TermSize, tail: &[Row], composer: &Composer) -> LiveFrame {
        let (composer_rows, status_rows) = self.fixed_rows(size, composer);
        let budget = self.tail_budget(size, composer);
        let mut rows = Vec::new();
        if tail.len() > budget && budget > 0 {
            rows.push(Row::from_sanitized("…".to_owned(), RowStyle::Dim));
            rows.extend(tail.iter().skip(tail.len() - (budget - 1)).cloned());
        } else if budget > 0 {
            rows.extend(tail.iter().cloned());
        }
        if status_rows > 0
            && let Some(status) = &self.status
        {
            rows.push(Row::truncated(
                status,
                RowStyle::Dim,
                WrapWidth::Columns(size.cols()),
            ));
        }
        let (input, (row, column)) = composer.layout(size.cols(), composer_rows);
        let top = rows.len();
        rows.extend(input);
        LiveFrame {
            rows,
            cursor: Some((top + row, column)),
        }
    }

    fn fixed_rows(&self, size: TermSize, composer: &Composer) -> (usize, usize) {
        let max = size.max_live_rows();
        let composer_rows = composer.wanted_rows(size.cols()).clamp(1, max);
        let status_rows = usize::from(self.status.is_some() && composer_rows < max);
        (composer_rows, status_rows)
    }
}
