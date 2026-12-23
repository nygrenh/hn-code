//! Escaping, size limits and the finished description.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use crate::budget::Work;

/// Largest description in full mode, in bytes.
pub const FULL_BYTES: usize = 1536;
/// Largest description in structure mode, in bytes.
pub const STRUCTURE_BYTES: usize = 600;
const CUT_NOTE: &str = "NOT SHOWN: the rest of this description\n";

/// What a description may contain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Values, samples and patterns, for output that a script asked for.
    Full,
    /// Names, types, counts and masked patterns, for output that nobody asked for.
    ///
    /// See the [crate documentation](crate#structure-mode) for what this guarantees.
    Structure,
}

impl Mode {
    /// The largest description in this mode, in bytes.
    pub fn max_bytes(self) -> usize {
        match self {
            Self::Full => FULL_BYTES,
            Self::Structure => STRUCTURE_BYTES,
        }
    }
}

/// A finished description: printable text of whole lines, within [`Mode::max_bytes`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Description {
    text: String,
    sampled: bool,
    work: Work,
}

impl Description {
    pub(crate) fn new(text: String, sampled: bool, work: Work, mode: Mode) -> Self {
        Self {
            text: fit(text, mode.max_bytes()),
            sampled,
            work,
        }
    }

    /// The description; every line ends with a line break.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Whether part of the data was not read in detail. The text says so too.
    pub fn is_sampled(&self) -> bool {
        self.sampled
    }

    /// The work this description took.
    pub fn work(&self) -> Work {
        self.work
    }
}

impl std::fmt::Display for Description {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl From<Description> for String {
    fn from(description: Description) -> Self {
        description.text
    }
}

/// How counts and nulls are written.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Style {
    pub(crate) mode: Mode,
    /// Counts are lower bounds and get a `+`.
    pub(crate) sampled: bool,
    pub(crate) null: &'static str,
    pub(crate) dict: &'static str,
}

impl Style {
    pub(crate) fn count(self, count: u64, text: &str) -> String {
        let more = if self.sampled { "+" } else { "" };
        if text.is_empty() {
            format!("{count}{more}x empty")
        } else {
            format!("{count}{more}x {text}")
        }
    }
}

/// Cuts at a line end and says so.
fn fit(mut text: String, limit: usize) -> String {
    if text.len() <= limit {
        return text;
    }
    let room = text.floor_char_boundary(limit.saturating_sub(CUT_NOTE.len() + 4));
    text.truncate(room);
    let line = text.rfind('\n').map_or(0, |at| at + 1);
    // Half a long line is worth more than none of it.
    if room - line > limit / 3 {
        text.push_str("...\n");
    } else {
        text.truncate(line);
    }
    text.push_str(CUT_NOTE);
    text
}

/// Writes text so that it stays on its line and cannot steer a terminal.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\u{1}' => out.push_str("<id>"),
            '\u{2}' => out.push_str("..."),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if is_unsafe(c) => {
                out.push_str(&format!("\\u{{{:x}}}", u32::from(c)));
            }
            c => out.push(c),
        }
    }
    out
}

/// Control characters, line separators, and characters that hide or reorder text.
pub(crate) fn is_unsafe(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}')
}

pub(crate) fn quote(text: &str) -> String {
    format!(
        "\"{}\"",
        escape(&text.replace('\\', "\\\\").replace('"', "\\\""))
    )
}

/// A key as is when it reads like a name, else quoted.
pub(crate) fn name(key: &str) -> String {
    let simple = key.starts_with(|c: char| c.is_alphanumeric() || "_$@".contains(c))
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || "_-$@./".contains(c));
    if simple { key.to_owned() } else { quote(key) }
}

/// Bytes in millions, for a share of a whole.
pub(crate) fn megabytes(bytes: u64) -> String {
    let tenths = bytes / 100_000;
    format!("{}.{}", tenths / 10, tenths % 10)
}

/// A whole percentage that never rounds up to 100 or down to 0.
pub(crate) fn percent(part: u64, whole: u64) -> String {
    match part
        .saturating_mul(100)
        .checked_div(whole.max(1))
        .unwrap_or_default()
    {
        0 => "under 1%".to_owned(),
        share => format!("{}%", share.min(99)),
    }
}
