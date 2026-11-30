//! Review screen: one row per answered section, each editable.
use crate::prelude::*;

/// Summary of the earlier steps that were given a review label, plus a
/// confirm row. The wizard fills the rows from the steps.
#[derive(Clone, Debug)]
pub struct Review {
    confirm: String,
    cursor: usize,
}

impl Review {
    /// A review whose last row reads `confirm`, such as "Create".
    pub fn new(confirm: &str) -> Self {
        Self {
            confirm: confirm.to_owned(),
            cursor: 0,
        }
    }

    pub(crate) fn confirm_label(&self) -> &str {
        &self.confirm
    }

    pub(crate) const fn cursor(&self) -> usize {
        self.cursor
    }

    /// Moves the cursor; row `sections` is the confirm row.
    pub(crate) fn key(&mut self, key: Key, sections: usize) {
        match key {
            Key::Up | Key::Char('k') => self.cursor = self.cursor.saturating_sub(1),
            Key::Down | Key::Char('j') => self.cursor = (self.cursor + 1).min(sections),
            Key::Home => self.cursor = 0,
            Key::End => self.cursor = sections,
            _ => {}
        }
    }

    /// Puts the cursor on the confirm row.
    pub(crate) const fn focus_confirm(&mut self, sections: usize) {
        self.cursor = sections;
    }
}
