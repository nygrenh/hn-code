//! Final screen with the next-step text.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

/// The last screen: a heading and what to do next.
#[derive(Clone, Debug, Default)]
pub struct Done {
    heading: String,
    lines: Vec<String>,
}

impl Done {
    /// A screen with a heading such as "Your model is ready".
    pub fn new(heading: &str) -> Self {
        Self {
            heading: heading.to_owned(),
            lines: Vec::new(),
        }
    }

    /// Appends a line of next-step text; empty lines separate paragraphs.
    #[must_use]
    pub fn line(mut self, line: &str) -> Self {
        self.lines.push(line.to_owned());
        self
    }

    pub(crate) fn heading(&self) -> &str {
        &self.heading
    }

    pub(crate) fn lines(&self) -> &[String] {
        &self.lines
    }
}
