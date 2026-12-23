//! Failed calls the script went on after, told to the model by subject and reason.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use serde_json::Value as Json;

use crate::effects::Intent;

/// Most failures the line names.
const MAX_NAMED: usize = 4;
/// Most bytes of a subject and of a reason the line shows.
const MAX_PART_BYTES: usize = 100;
/// The arguments that say what a call was about, best first.
const SUBJECTS: [&str; 3] = ["command", "pattern", "path"];

/// One call that raised in the script.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Failure {
    /// The tool, its subject and the reason.
    text: String,
    /// What the raised exception says.
    message: String,
}

impl Failure {
    pub(super) fn new(tool: &str, subject: &str, message: &str) -> Self {
        // The line names the tool itself.
        let reason = ["failed: ", ": "]
            .into_iter()
            .find_map(|joint| message.strip_prefix(tool)?.trim_start().strip_prefix(joint))
            .unwrap_or(message);
        let subject = if subject.is_empty() {
            String::new()
        } else {
            format!(" {subject}")
        };
        Self {
            text: format!("{tool}{subject} ({})", bounded(reason)),
            message: message.to_owned(),
        }
    }

    /// Whether `diagnostic` is that of this failure's own exception.
    fn raised(&self, diagnostic: &str) -> bool {
        let start = self.message.lines().next().unwrap_or_default();
        diagnostic.contains(start.get(..start.floor_char_boundary(60)).unwrap_or(start))
    }
}

/// What a call was about, as one bounded line; empty when its arguments do not say.
pub(super) fn subject(intent: &Intent) -> String {
    let Ok(Json::Object(args)) = serde_json::from_str(&intent.args) else {
        return String::new();
    };
    SUBJECTS
        .iter()
        .find_map(|name| args.get(*name)?.as_str())
        .map_or_else(String::new, bounded)
}

/// `text` on one line, cut to [`MAX_PART_BYTES`].
pub(super) fn bounded(text: &str) -> String {
    let line = text.replace(char::is_control, " ");
    let line = line.trim();
    if line.len() <= MAX_PART_BYTES {
        return line.to_owned();
    }
    let end = line.floor_char_boundary(MAX_PART_BYTES);
    format!("{}...", line.get(..end).unwrap_or_default())
}

/// The failures the script got, and those it only just got.
#[derive(Debug, Default)]
pub(super) struct Failures {
    named: Vec<String>,
    count: usize,
    /// Those of the latest answer: the script may end at one of them.
    latest: Vec<Failure>,
}

impl Failures {
    /// Starts a new answer: the script went on after the one before.
    pub(super) fn answered(&mut self) {
        for failure in self.latest.drain(..) {
            self.count += 1;
            if self.named.len() < MAX_NAMED {
                self.named.push(failure.text);
            }
        }
    }

    pub(super) fn add(&mut self, failure: Failure) {
        self.latest.push(failure);
    }

    /// Returns one bounded line on the failures the script went on after, if any.
    ///
    /// `raised` is the exception that ended the script; the answer that caused it is left out.
    pub(super) fn line(mut self, raised: Option<&str>) -> Option<String> {
        if raised.is_some_and(|text| self.latest.iter().any(|failure| failure.raised(text))) {
            self.latest.clear();
        }
        self.answered();
        if self.count == 0 {
            return None;
        }
        let mut named = self.named.join("; ");
        let more = self.count - self.named.len();
        if more > 0 {
            named.push_str(&format!("; {more} more"));
        }
        let calls = if self.count == 1 { "call" } else { "calls" };
        Some(format!(
            "{} {calls} failed and the script went on: {named}",
            self.count
        ))
    }
}

#[cfg(test)]
mod tests;
