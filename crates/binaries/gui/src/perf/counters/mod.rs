//! Deterministic work counts, per thread so parallel tests do not mix.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::cell::Cell;

/// Monotonic; compare two readings with [`Counters::since`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Counters {
    /// `App::view` calls.
    pub(crate) rebuilds: u64,
    pub(crate) markdown_parses: u64,
    /// Transcript texts the view had to parse itself.
    pub(crate) prepared_misses: u64,
    /// Transcript rows constructed.
    pub(crate) rows_built: u64,
    pub(crate) approval_cards: u64,
    pub(crate) plan_cards: u64,
    /// Lines of stored changes laid out on approval cards.
    pub(crate) diff_rows: u64,
    /// Script calls listed: chips and history rows.
    pub(crate) script_rows: u64,
    /// Rows of the scratch files dialog.
    pub(crate) file_rows: u64,
    pub(crate) panes_built: u64,
    pub(crate) snapshots_applied: u64,
    /// `Line` texts shaped.
    pub(crate) lines_reshaped: u64,
    /// Shaped characters drawn as boxes for lack of a font.
    pub(crate) missing_glyphs: u64,
    /// Redraws the probe saw.
    pub(crate) redraws: u64,
}

thread_local! {
    static COUNTS: Cell<Counters> = Cell::new(Counters::default());
}

/// Changes this thread's counts.
pub(crate) fn count(change: impl FnOnce(&mut Counters)) {
    let mut counts = COUNTS.get();
    change(&mut counts);
    COUNTS.set(counts);
}

impl Counters {
    pub(crate) fn now() -> Self {
        COUNTS.get()
    }

    pub(crate) const fn since(self, earlier: Self) -> Self {
        Self {
            rebuilds: self.rebuilds.saturating_sub(earlier.rebuilds),
            markdown_parses: self.markdown_parses.saturating_sub(earlier.markdown_parses),
            prepared_misses: self.prepared_misses.saturating_sub(earlier.prepared_misses),
            rows_built: self.rows_built.saturating_sub(earlier.rows_built),
            plan_cards: self.plan_cards.saturating_sub(earlier.plan_cards),
            approval_cards: self.approval_cards.saturating_sub(earlier.approval_cards),
            diff_rows: self.diff_rows.saturating_sub(earlier.diff_rows),
            script_rows: self.script_rows.saturating_sub(earlier.script_rows),
            file_rows: self.file_rows.saturating_sub(earlier.file_rows),
            panes_built: self.panes_built.saturating_sub(earlier.panes_built),
            snapshots_applied: self
                .snapshots_applied
                .saturating_sub(earlier.snapshots_applied),
            lines_reshaped: self.lines_reshaped.saturating_sub(earlier.lines_reshaped),
            missing_glyphs: self.missing_glyphs.saturating_sub(earlier.missing_glyphs),
            redraws: self.redraws.saturating_sub(earlier.redraws),
        }
    }
}
