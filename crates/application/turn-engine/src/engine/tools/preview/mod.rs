//! Keeps the head and tail of a script's printed output for the durable preview.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::{Mutex, PoisonError};

use agent::{MAX_TOOL_PREVIEW_BYTES, OutputWrite, ScriptOutput};

const MARKER_BYTES: usize = 64;
const HALF_BYTES: usize = (MAX_TOOL_PREVIEW_BYTES - MARKER_BYTES) / 2;

#[derive(Default)]
struct Kept {
    head: String,
    tail: String,
    total: usize,
}

/// Forwards prints and remembers a bounded head and tail of what was accepted.
pub(super) struct PreviewOutput<'a> {
    inner: &'a dyn ScriptOutput,
    kept: Mutex<Kept>,
}

impl<'a> PreviewOutput<'a> {
    pub(super) fn new(inner: &'a dyn ScriptOutput) -> Self {
        Self {
            inner,
            kept: Mutex::new(Kept::default()),
        }
    }

    /// The preview, within [`MAX_TOOL_PREVIEW_BYTES`]; empty when nothing was printed.
    pub(super) fn text(&self) -> String {
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let tail = last_bytes(&kept.tail, HALF_BYTES);
        let omitted = kept.total - kept.head.len() - tail.len();
        if omitted == 0 {
            return format!("{}{tail}", kept.head);
        }
        format!("{}\n[... {omitted} bytes omitted ...]\n{tail}", kept.head)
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
        // The head closes at the first text that does not fit whole.
        let room = if kept.tail.is_empty() {
            HALF_BYTES - kept.head.len()
        } else {
            0
        };
        let (head, rest) = text.split_at(text.floor_char_boundary(room));
        kept.head.push_str(head);
        kept.tail.push_str(last_bytes(rest, HALF_BYTES));
        if kept.tail.len() > 2 * HALF_BYTES {
            kept.tail = last_bytes(&kept.tail, HALF_BYTES).to_owned();
        }
        written
    }
}

fn last_bytes(text: &str, max: usize) -> &str {
    let start = text.ceil_char_boundary(text.len().saturating_sub(max));
    text.get(start..).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Accept;
    impl ScriptOutput for Accept {
        fn print(&self, _: &str) -> OutputWrite {
            OutputWrite::Accepted
        }
    }

    #[test]
    fn short_output_is_whole_and_long_output_keeps_both_ends() {
        let output = PreviewOutput::new(&Accept);
        assert_eq!(output.text(), "");
        output.print("one\n");
        output.print("two\n");
        assert_eq!(output.text(), "one\ntwo\n");
        for index in 0..5_000 {
            output.print(&format!("€ line {index}\n"));
        }
        output.print("the end");
        let text = output.text();
        assert!(text.len() <= MAX_TOOL_PREVIEW_BYTES, "{}", text.len());
        assert!(text.starts_with("one\ntwo\n") && text.ends_with("the end"));
        let omitted: usize = text
            .split_once("[... ")
            .and_then(|(_, rest)| rest.split_once(" bytes omitted ...]\n"))
            .and_then(|(count, _)| count.parse().ok())
            .expect("marker");
        let kept = text.len() - format!("\n[... {omitted} bytes omitted ...]\n").len();
        let total: usize = 8
            + 7
            + (0..5_000)
                .map(|i| format!("€ line {i}\n").len())
                .sum::<usize>();
        assert_eq!(kept + omitted, total);
    }

    #[test]
    fn one_huge_print_is_bounded() {
        let output = PreviewOutput::new(&Accept);
        output.print(&"é".repeat(1 << 20));
        assert!(output.text().len() <= MAX_TOOL_PREVIEW_BYTES);
    }
}
