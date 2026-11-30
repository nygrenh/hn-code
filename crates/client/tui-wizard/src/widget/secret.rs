//! Masked secret input.
use crate::prelude::*;

use super::{Flow, LineEditor};
use crate::Secret;

/// A masked field that shows only the length of what was typed or pasted.
#[derive(Debug, Default)]
pub struct SecretInput {
    editor: LineEditor,
    placeholder: String,
}

impl SecretInput {
    /// An empty field.
    pub fn new() -> Self {
        Self::default()
    }

    /// Hint shown while the field is empty.
    #[must_use]
    pub fn placeholder(mut self, placeholder: &str) -> Self {
        placeholder.clone_into(&mut self.placeholder);
        self
    }

    pub(crate) fn placeholder_text(&self) -> &str {
        &self.placeholder
    }

    pub(crate) const fn editor(&self) -> &LineEditor {
        &self.editor
    }

    pub(crate) fn answer(&self) -> Answer {
        Answer::Secret(Secret::new(self.editor.text().to_owned()))
    }

    pub(crate) fn summary(&self) -> String {
        match self.editor.len() {
            0 => "(none)".to_owned(),
            n => format!("{} ({n} characters)", "\u{2022}".repeat(n.min(8))),
        }
    }

    pub(crate) fn paste(&mut self, text: &str) {
        self.editor.paste(text);
    }

    pub(crate) fn key(&mut self, key: Key) -> Flow {
        if key == Key::Enter {
            return Flow::Submit;
        }
        self.editor.key(key);
        Flow::Stay
    }
}

impl Drop for SecretInput {
    fn drop(&mut self) {
        self.editor.wipe();
    }
}
