//! Keeps the head and tail of a script's printed output for the durable preview.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::{Mutex, PoisonError};

use agent::{CallIdPrefix, MAX_TOOL_PREVIEW_BYTES, OutputWrite, ScriptOutput};
use session::re_exports::ToolCallId;

/// Room for the marker with four counts of 20 digits.
const MARKER_BYTES: usize = 224;
const HALF_BYTES: usize = (MAX_TOOL_PREVIEW_BYTES - MARKER_BYTES) / 2;

#[derive(Default)]
struct Kept {
    /// The first [`MAX_TOOL_PREVIEW_BYTES`].
    head: String,
    /// Up to twice [`HALF_BYTES`] of what follows the head.
    tail: String,
    total: usize,
    newlines: usize,
}

/// Forwards prints and remembers a bounded head and tail of what was accepted.
pub(super) struct PreviewOutput<'a> {
    inner: &'a dyn ScriptOutput,
    /// The script, whose whole output can be recalled.
    script: ToolCallId,
    kept: Mutex<Kept>,
}

impl<'a> PreviewOutput<'a> {
    pub(super) fn new(inner: &'a dyn ScriptOutput, script: ToolCallId) -> Self {
        Self {
            inner,
            script,
            kept: Mutex::new(Kept::default()),
        }
    }

    /// The preview, within [`MAX_TOOL_PREVIEW_BYTES`]; empty when nothing was printed.
    pub(super) fn text(&self) -> String {
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.total == kept.head.len() {
            return kept.head.clone();
        }
        kept.ends(self.script)
    }
}

impl Kept {
    /// Both ends, cut at line ends when each has one, around a marker of what is left out.
    fn ends(&self, script: ToolCallId) -> String {
        let head_end = self.head.floor_char_boundary(HALF_BYTES);
        let head = self.head.get(..head_end).unwrap_or_default();
        // The text right after a short tail is still in the head.
        let recent = format!("{}{}", self.head, self.tail);
        let recent = if self.head.len() + self.tail.len() == self.total {
            recent.as_str()
        } else {
            self.tail.as_str()
        };
        let tail = last_bytes(recent, HALF_BYTES);
        if let (Some(head_end), Some(tail_start)) = (head.rfind('\n'), tail.find('\n'))
            && let (Some(head), Some(tail)) = (head.get(..=head_end), tail.get(tail_start + 1..))
            && !tail.is_empty()
        {
            let lines = self.newlines + usize::from(!tail.ends_with('\n'));
            let first = head.lines().count() + 1;
            let last = lines - tail.lines().count();
            let omitted = self.total - head.len() - tail.len();
            let what = format!(
                "lines {first}-{last} of the {lines} this script printed ({omitted} bytes)"
            );
            return format!("{head}{}{tail}", marker(&what, script));
        }
        let omitted = self.total - head.len() - tail.len();
        let what = format!("{omitted} of the {} bytes this script printed", self.total);
        format!("{head}\n{}{tail}", marker(&what, script))
    }
}

impl ScriptOutput for PreviewOutput<'_> {
    fn print(&self, text: &str) -> OutputWrite {
        let written = self.inner.print(text);
        if written == OutputWrite::Truncated {
            return written;
        }
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.total = kept.total.saturating_add(text.len());
        kept.newlines = kept.newlines.saturating_add(text.matches('\n').count());
        // The head closes at the first text that does not fit whole.
        let room = if kept.tail.is_empty() {
            MAX_TOOL_PREVIEW_BYTES - kept.head.len()
        } else {
            0
        };
        let (head, rest) = text.split_at(text.floor_char_boundary(room));
        kept.head.push_str(head);
        kept.tail.push_str(last_bytes(rest, HALF_BYTES));
        if rest.len() > HALF_BYTES {
            kept.tail = last_bytes(rest, HALF_BYTES).to_owned();
        } else if kept.tail.len() > 2 * HALF_BYTES {
            kept.tail = last_bytes(&kept.tail, HALF_BYTES).to_owned();
        }
        written
    }
}

/// The line in place of `what`; it tells the model that it has not read that part.
fn marker(what: &str, script: ToolCallId) -> String {
    let id = CallIdPrefix::short(script);
    format!(
        "[... NOT SHOWN: {what}. You have not read them; recall(\"{id}\")[\"text\"] has the whole output ...]\n"
    )
}

fn last_bytes(text: &str, max: usize) -> &str {
    let start = text.ceil_char_boundary(text.len().saturating_sub(max));
    text.get(start..).unwrap_or_default()
}

#[cfg(test)]
mod tests;
