//! Layout of the redrawn bottom region: streaming tail, status, composer.
use crate::prelude::*;

use crate::approval::ApprovalPrompt;
use crate::choice::ChoicePrompt;
use crate::composer::Composer;
use crate::plan::PlanPrompt;
use crate::quiet::Answers;

/// What owns the input rows: the composer, or an approval prompt in its place.
#[derive(Clone, Copy, Debug)]
pub enum Focus<'a> {
    /// The message composer.
    Composer(&'a Composer),
    /// An approval prompt, which takes the composer's focus.
    Prompt(&'a ApprovalPrompt, Answers),
    /// A plan's question: above the composer, or in its place once it has the keys.
    Plan(&'a PlanPrompt, &'a Composer),
    /// A one-key question, such as the conflict prompt.
    Choice(&'a ChoicePrompt, Answers),
}

impl Focus<'_> {
    fn wanted_rows(self, width: u16) -> usize {
        match self {
            Self::Composer(composer) => composer.wanted_rows(width),
            Self::Prompt(prompt, answers) => prompt.wanted_rows(width, answers),
            Self::Plan(plan, _) if plan.focused() => plan.wanted_rows(width),
            Self::Plan(plan, composer) => {
                plan.banner(width, usize::MAX).len() + composer.wanted_rows(width)
            }
            Self::Choice(choice, answers) => choice.wanted_rows(width, answers),
        }
    }

    fn layout(self, width: u16, rows: usize) -> (Vec<Row>, Option<(usize, usize)>) {
        match self {
            Self::Composer(composer) => {
                let (rows, cursor) = composer.layout(width, rows);
                (rows, Some(cursor))
            }
            Self::Prompt(prompt, answers) => prompt.layout(width, rows, answers),
            Self::Plan(plan, _) if plan.focused() => plan.layout(width, rows),
            Self::Plan(plan, composer) => {
                // The input comes first when the terminal is too small for both.
                let input = composer.wanted_rows(width).min(rows);
                let mut above = plan.banner(width, rows - input);
                let hint = client_present::plan_hint();
                let (input, (row, column)) = composer.layout_hinted(hint, width, input);
                let cursor = (above.len() + row, column);
                above.extend(input);
                (above, Some(cursor))
            }
            Self::Choice(choice, answers) => (choice.layout(width, rows, answers), None),
        }
    }
}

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
/// newest rows), an optional status line, and the composer or approval prompt.
///
/// The region is at most `rows - 1` tall (one row on a one-row terminal), so it
/// never scrolls its own rows into scrollback. The input keeps at least one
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
        self.focus_budget(size, Focus::Composer(composer))
    }

    /// Rows left for the transcript tail at `size` with `focus` below it.
    pub fn focus_budget(&self, size: TermSize, focus: Focus<'_>) -> usize {
        let (input_rows, status_rows) = self.fixed_rows(size, focus);
        size.max_live_rows()
            .saturating_sub(input_rows)
            .saturating_sub(status_rows)
    }

    /// Lays out `tail`, the status line and `composer` at `size`.
    pub fn layout(&self, size: TermSize, tail: &[Row], composer: &Composer) -> LiveFrame {
        self.layout_focus(size, tail, Focus::Composer(composer))
    }

    /// Lays out `tail`, the status line and `focus` at `size`.
    pub fn layout_focus(&self, size: TermSize, tail: &[Row], focus: Focus<'_>) -> LiveFrame {
        self.layout_panel(size, tail, &[], focus)
    }

    /// Lays out `tail`, then `panel` (such as the queue panel), the status
    /// line and `focus`. `panel` must fit [`Self::focus_budget`]; the tail
    /// gets what it leaves.
    pub fn layout_panel(
        &self,
        size: TermSize,
        tail: &[Row],
        panel: &[Row],
        focus: Focus<'_>,
    ) -> LiveFrame {
        let (input_rows, status_rows) = self.fixed_rows(size, focus);
        let room = self.focus_budget(size, focus);
        let panel = panel.get(..panel.len().min(room)).unwrap_or_default();
        let budget = room - panel.len();
        let mut rows = Vec::new();
        if tail.len() > budget && budget > 0 {
            rows.push(Row::from_sanitized("…".to_owned(), RowStyle::Dim));
            rows.extend(tail.iter().skip(tail.len() - (budget - 1)).cloned());
        } else if budget > 0 {
            rows.extend(tail.iter().cloned());
        }
        rows.extend(panel.iter().cloned());
        if status_rows > 0
            && let Some(status) = &self.status
        {
            rows.push(Row::truncated(
                status,
                RowStyle::Dim,
                WrapWidth::Columns(size.cols()),
            ));
        }
        let (input, cursor) = focus.layout(size.cols(), input_rows);
        let top = rows.len();
        rows.extend(input);
        LiveFrame {
            rows,
            cursor: cursor.map(|(row, column)| (top + row, column)),
        }
    }

    fn fixed_rows(&self, size: TermSize, focus: Focus<'_>) -> (usize, usize) {
        let max = size.max_live_rows();
        let input_rows = focus.wanted_rows(size.cols()).clamp(1, max);
        let status_rows = usize::from(self.status.is_some() && input_rows < max);
        (input_rows, status_rows)
    }
}
