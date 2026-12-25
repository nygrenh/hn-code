//! A one-key question that takes the composer's place, such as the conflict
//! prompt (rebase or discard).
use crate::prelude::*;

use crate::composer::ComposerKey;
use crate::quiet::Answers;
use crate::text::prefixed_rows;

/// Prefixes of the question's first and later rows.
const QUESTION: (&str, &str) = ("! ", "  ");
/// Prefix of the hint rows.
const HINT: (&str, &str) = ("  ", "  ");

/// Stands for rows that do not fit.
const CUT: &str = "Make the window larger to read the rest.";

/// A question answered by one letter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChoicePrompt {
    question: String,
    detail: String,
    choices: Vec<(char, String)>,
}

impl ChoicePrompt {
    /// A question without choices yet.
    pub fn new(question: &str) -> Self {
        Self {
            question: question.to_owned(),
            detail: String::new(),
            choices: Vec::new(),
        }
    }

    /// Adds `detail` under the question, one line each.
    #[must_use]
    pub fn with_detail(mut self, detail: &str) -> Self {
        detail.clone_into(&mut self.detail);
        self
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

    /// Whether any key does something.
    pub(crate) const fn has_choices(&self) -> bool {
        !self.choices.is_empty()
    }

    pub(crate) fn wanted_rows(&self, width: u16, answers: Answers) -> usize {
        self.layout(width, usize::MAX, answers).len()
    }

    /// Rows within `max_rows` (at least one). The choices are kept before the detail, whose
    /// last row says when more of it does not fit.
    pub(crate) fn layout(&self, width: u16, max_rows: usize, answers: Answers) -> Vec<Row> {
        let wrap = WrapWidth::Columns(width);
        let mut rows = prefixed_rows(&self.question, wrap, RowStyle::Bold, QUESTION);
        if !self.detail.is_empty() {
            rows.extend(prefixed_rows(&self.detail, wrap, RowStyle::Plain, HINT));
        }
        let hint = self
            .choices
            .iter()
            .map(|(key, label)| format!("{key} {label}"))
            .collect::<Vec<_>>()
            .join("   ");
        let mut hints = if hint.is_empty() {
            Vec::new()
        } else {
            prefixed_rows(&answers.mark(hint), wrap, RowStyle::Dim, HINT)
        };
        let room = max_rows.saturating_sub(hints.len()).max(1);
        if rows.len() > room {
            rows.truncate(room);
            if room > 1 {
                rows.pop();
                rows.extend(
                    prefixed_rows(CUT, wrap, RowStyle::Dim, HINT)
                        .into_iter()
                        .take(1),
                );
            }
        }
        hints.truncate(max_rows.saturating_sub(rows.len()));
        rows.extend(hints);
        rows
    }
}
