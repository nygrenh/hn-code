//! Free-text input.
use crate::prelude::*;

use super::{Flow, LineEditor};

/// A single-line text field with an optional default and placeholder.
#[derive(Clone, Debug, Default)]
pub struct TextInput {
    editor: LineEditor,
    placeholder: String,
}

impl TextInput {
    /// An empty field.
    pub fn new() -> Self {
        Self::default()
    }

    /// Prefills the field; the cursor goes to the end.
    #[must_use]
    pub fn initial(mut self, value: &str) -> Self {
        self.editor = LineEditor::with_text(value);
        self
    }

    /// Hint shown while the field is empty.
    #[must_use]
    pub fn placeholder(mut self, placeholder: &str) -> Self {
        placeholder.clone_into(&mut self.placeholder);
        self
    }

    /// Replaces the text; the cursor goes to the end.
    pub(crate) fn set_value(&mut self, value: &str) {
        self.editor = LineEditor::with_text(value);
    }

    /// The current text.
    pub fn value(&self) -> &str {
        self.editor.text()
    }

    pub(crate) fn placeholder_text(&self) -> &str {
        &self.placeholder
    }

    pub(crate) const fn editor(&self) -> &LineEditor {
        &self.editor
    }

    pub(crate) fn answer(&self) -> Answer {
        Answer::Text(self.editor.text().to_owned())
    }

    pub(crate) fn summary(&self) -> String {
        match self.editor.text() {
            "" => "(empty)".to_owned(),
            text => text.to_owned(),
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
