//! Filterable multi-column list with loading and error states.
use crate::prelude::*;

use super::{Flow, LineEditor};

/// A column header and its widest allowed cell.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Column {
    /// Header text.
    pub title: String,
    /// Cells are cut to this many columns.
    pub max_width: usize,
    /// Right-align the cells (numbers).
    pub right: bool,
}

impl Column {
    /// A left-aligned column up to 40 cells wide.
    pub fn new(title: &str) -> Self {
        Self {
            title: title.to_owned(),
            max_width: 40,
            right: false,
        }
    }

    /// Sets the widest allowed cell.
    #[must_use]
    pub const fn max_width(mut self, width: usize) -> Self {
        self.max_width = width;
        self
    }

    /// Right-aligns the cells.
    #[must_use]
    pub const fn right(mut self) -> Self {
        self.right = true;
        self
    }
}

/// One selectable row: a stable key plus one cell per column.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchRow {
    /// Stable identifier returned as the answer.
    pub key: String,
    /// Cell texts, one per column.
    pub cells: Vec<String>,
}

/// Where the list's data stands.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum SearchStatus {
    /// Nothing arrived yet.
    Loading,
    /// Some rows are shown while more are still coming.
    LoadingMore,
    /// Everything arrived.
    Ready,
    /// Loading failed with this human message; F5 retries.
    Failed(String),
}

/// A list the user narrows by typing; the caller supplies rows over time.
#[derive(Clone, Debug)]
pub struct SearchList {
    columns: Vec<Column>,
    rows: Vec<SearchRow>,
    status: SearchStatus,
    filter: LineEditor,
    cursor: usize,
    requested: bool,
    custom: Option<String>,
    custom_row: Option<SearchRow>,
}

impl SearchList {
    /// An empty list in the loading state.
    pub const fn new(columns: Vec<Column>) -> Self {
        Self {
            columns,
            rows: Vec::new(),
            status: SearchStatus::Loading,
            filter: LineEditor::new_empty(),
            cursor: 0,
            requested: false,
            custom: None,
            custom_row: None,
        }
    }

    /// Offers the typed filter itself as a last row labelled `label` plus the
    /// text, for values missing from the rows; its key is the trimmed filter.
    #[must_use]
    pub fn allow_custom(mut self, label: &str) -> Self {
        self.custom = Some(label.to_owned());
        self
    }

    /// Recomputes the typed-value row after the filter or the rows changed.
    fn refresh_custom(&mut self) {
        let text = self.filter.text().trim().to_owned();
        self.custom_row = match &self.custom {
            Some(label)
                if !text.is_empty()
                    && !self
                        .rows
                        .iter()
                        .any(|row| row.key.eq_ignore_ascii_case(&text)) =>
            {
                Some(SearchRow {
                    key: text.clone(),
                    cells: vec![format!("{label} {text}")],
                })
            }
            _ => None,
        };
    }

    pub(crate) fn columns(&self) -> &[Column] {
        &self.columns
    }

    pub(crate) const fn status(&self) -> &SearchStatus {
        &self.status
    }

    pub(crate) const fn filter(&self) -> &LineEditor {
        &self.filter
    }

    pub(crate) const fn cursor(&self) -> usize {
        self.cursor
    }

    pub(crate) fn set_status(&mut self, status: SearchStatus) {
        self.status = status;
    }

    /// Marks the first load as requested; true the first time only.
    pub(crate) const fn take_first_request(&mut self) -> bool {
        let first = !self.requested;
        self.requested = true;
        first
    }

    pub(crate) const fn is_loading(&self) -> bool {
        matches!(self.status, SearchStatus::Loading)
    }

    pub(crate) fn reset_for_reload(&mut self) {
        self.status = SearchStatus::Loading;
        self.rows.clear();
        self.cursor = 0;
        self.refresh_custom();
    }

    /// Forgets the rows and makes the next entry request a load.
    pub(crate) fn forget_rows(&mut self) {
        self.reset_for_reload();
        self.requested = false;
    }

    pub(crate) fn replace_rows(&mut self, rows: Vec<SearchRow>) {
        self.rows = rows;
        self.refresh_custom();
        self.status = SearchStatus::Ready;
        self.cursor = self.cursor.min(self.visible().len().saturating_sub(1));
    }

    pub(crate) fn append_rows(&mut self, rows: Vec<SearchRow>, more: bool) {
        self.rows.extend(rows);
        self.refresh_custom();
        self.status = if more {
            SearchStatus::LoadingMore
        } else {
            SearchStatus::Ready
        };
    }

    /// Rows matching every word of the filter, case-insensitively, in order.
    pub(crate) fn visible(&self) -> Vec<&SearchRow> {
        let filter = self.filter.text().to_lowercase();
        self.rows
            .iter()
            .filter(|row| {
                let haystack = row.cells.join(" ").to_lowercase();
                filter
                    .split_whitespace()
                    .all(|word| haystack.contains(word) || row.key.to_lowercase().contains(word))
            })
            .chain(self.custom_row.as_ref())
            .collect()
    }

    pub(crate) fn answer(&self) -> Option<Answer> {
        self.visible()
            .get(self.cursor)
            .map(|row| Answer::Choice(row.key.clone()))
    }

    pub(crate) fn summary(&self) -> String {
        self.visible()
            .get(self.cursor)
            .map_or_else(String::new, |row| row.key.clone())
    }

    pub(crate) fn paste(&mut self, text: &str) {
        self.filter.paste(text);
        self.refresh_custom();
        self.cursor = 0;
    }

    pub(crate) fn key(&mut self, key: Key) -> Flow {
        let last = self.visible().len().saturating_sub(1);
        match key {
            Key::Up => self.cursor = self.cursor.saturating_sub(1),
            Key::Down => self.cursor = (self.cursor + 1).min(last),
            Key::PageUp => self.cursor = self.cursor.saturating_sub(10),
            Key::PageDown => self.cursor = (self.cursor + 10).min(last),
            Key::Enter => return Flow::Submit,
            Key::F5 if matches!(self.status, SearchStatus::Failed(_)) => return Flow::Reload,
            key => {
                if self.filter.key(key) {
                    self.refresh_custom();
                    self.cursor = 0;
                }
            }
        }
        Flow::Stay
    }
}
