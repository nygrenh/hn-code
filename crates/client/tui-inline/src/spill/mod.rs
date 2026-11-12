//! Where an open block may be cut so its head can move to scrollback early.
use crate::prelude::*;

use crate::text::wrap;

/// The byte length of the shortest stable prefix of `text` whose rows cover
/// `overflow`, or the longest stable prefix when none does; 0 when nothing is
/// stable.
///
/// A prefix is stable when it ends with a newline outside a code fence, so its
/// rows cannot change as more text arrives.
pub(crate) fn stable_cut(text: &str, width: WrapWidth, overflow: usize) -> usize {
    let mut cut = 0;
    let mut rows = 0;
    let mut in_fence = false;
    let mut start = 0;
    for (index, _) in text.match_indices('\n') {
        let end = index + 1;
        let line = text.get(start..index).unwrap_or_default();
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        }
        rows += wrap(line, width).len().max(1);
        start = end;
        if !in_fence {
            cut = end;
            if rows >= overflow {
                break;
            }
        }
    }
    cut
}
