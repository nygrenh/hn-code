//! A one-key question that takes the composer's place, such as the conflict
//! prompt (rebase or discard).
use crate::prelude::*;

use crate::composer::ComposerKey;
use crate::text::prefixed_rows;

/// Prefixes of the question's first and later rows.
const QUESTION: (&str, &str) = ("! ", "  ");
/// Prefix of the hint rows.
const HINT: (&str, &str) = ("  ", "  ");

/// A question answered by one letter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChoicePrompt {
    question: String,
    choices: Vec<(char, String)>,
}

impl ChoicePrompt {
    /// A question without choices yet.
    pub fn new(question: &str) -> Self {
        Self {
            question: question.to_owned(),
            choices: Vec::new(),
        }
    }

    /// Adds the choice `key`, described by `label`; keys match case-insensitively.
    #[must_use]
    pub fn with_choice(mut self, key: char, label: &str) -> Self {
        self.choices
            .push((key.to_ascii_lowercase(), label.to_owned()));
        self
    }

    /// The question.
    pub fn question(&self) -> &str {
        &self.question
    }

    /// The choice `key` picks, if it is one.
    pub fn apply(&self, key: &ComposerKey) -> Option<char> {
        let ComposerKey::Char(ch) = key else {
            return None;
        };
        let ch = ch.to_ascii_lowercase();
        self.choices
            .iter()
            .any(|(choice, _)| *choice == ch)
            .then_some(ch)
    }

    pub(crate) fn wanted_rows(&self, width: u16) -> usize {
        self.layout(width, usize::MAX).len()
    }

    /// Rows within `max_rows` (at least one); the question is kept first.
    pub(crate) fn layout(&self, width: u16, max_rows: usize) -> Vec<Row> {
        let wrap = WrapWidth::Columns(width);
        let mut rows = prefixed_rows(&self.question, wrap, RowStyle::Bold, QUESTION);
        rows.truncate(max_rows.saturating_sub(1).max(1));
        let hint = self
            .choices
            .iter()
            .map(|(key, label)| format!("{key} {label}"))
            .collect::<Vec<_>>()
            .join("   ");
        let mut hints = prefixed_rows(&hint, wrap, RowStyle::Dim, HINT);
        hints.truncate(max_rows.saturating_sub(rows.len()));
        rows.extend(hints);
        rows
    }
}
