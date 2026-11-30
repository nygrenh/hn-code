//! Single-choice list with one-line descriptions.
use crate::prelude::*;

use super::Flow;

/// One choice: a stable key, a label and a one-line description.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SelectItem {
    /// Stable identifier returned as the answer.
    pub key: String,
    /// Text shown to the user.
    pub label: String,
    /// One-line explanation; may be empty.
    pub description: String,
}

impl SelectItem {
    /// An item without a description.
    pub fn new(key: &str, label: &str) -> Self {
        Self {
            key: key.to_owned(),
            label: label.to_owned(),
            description: String::new(),
        }
    }

    /// Adds the description.
    #[must_use]
    pub fn describe(mut self, description: &str) -> Self {
        description.clone_into(&mut self.description);
        self
    }
}

/// A list where exactly one item is chosen; the default starts selected.
#[derive(Clone, Debug, Default)]
pub struct Select {
    items: Vec<SelectItem>,
    cursor: usize,
    default: usize,
    auto_skip: bool,
}

impl Select {
    /// An empty list.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends an item.
    #[must_use]
    pub fn item(mut self, item: SelectItem) -> Self {
        self.items.push(item);
        self
    }

    /// Preselects (and marks) the item with `key`; unknown keys are ignored.
    #[must_use]
    pub fn default_key(mut self, key: &str) -> Self {
        self.set_default(key);
        self
    }

    /// Skips the step when only one item exists, answering it automatically.
    #[must_use]
    pub const fn auto_skip_single(mut self) -> Self {
        self.auto_skip = true;
        self
    }

    pub(crate) fn set_items(&mut self, items: Vec<SelectItem>) {
        self.items = items;
        self.cursor = self.cursor.min(self.items.len().saturating_sub(1));
        self.default = self.default.min(self.items.len().saturating_sub(1));
    }

    pub(crate) fn set_default(&mut self, key: &str) {
        if let Some(index) = self.items.iter().position(|item| item.key == key) {
            self.default = index;
            self.cursor = index;
        }
    }

    pub(crate) fn items(&self) -> &[SelectItem] {
        &self.items
    }

    pub(crate) const fn cursor(&self) -> usize {
        self.cursor
    }

    pub(crate) const fn default_index(&self) -> usize {
        self.default
    }

    /// The answer when the step is skipped for having a single item.
    pub(crate) fn auto_answer(&self) -> Option<Answer> {
        match (self.auto_skip, self.items.as_slice()) {
            (true, [only]) => Some(Answer::Choice(only.key.clone())),
            _ => None,
        }
    }

    pub(crate) fn answer(&self) -> Option<Answer> {
        self.items
            .get(self.cursor)
            .map(|item| Answer::Choice(item.key.clone()))
    }

    pub(crate) fn summary(&self) -> String {
        self.items
            .get(self.cursor)
            .map_or_else(String::new, |item| item.label.clone())
    }

    pub(crate) fn key(&mut self, key: Key) -> Flow {
        let last = self.items.len().saturating_sub(1);
        match key {
            Key::Up | Key::Char('k') => self.cursor = self.cursor.saturating_sub(1),
            Key::Down | Key::Char('j') => self.cursor = (self.cursor + 1).min(last),
            Key::Home => self.cursor = 0,
            Key::End => self.cursor = last,
            Key::Enter => return Flow::Submit,
            _ => {}
        }
        Flow::Stay
    }
}
