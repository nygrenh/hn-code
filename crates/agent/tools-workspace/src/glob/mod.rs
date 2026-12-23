//! Path globs for `search` and `find_files`, in time bounded by pattern × path length.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

/// Longest accepted glob, in bytes.
pub(crate) const MAX_GLOB_BYTES: usize = 1024;

/// Matches a `/`-separated path. `*` and `?` stay within a segment and a whole
/// `**` segment spans any number of segments. A pattern without `/` matches
/// the file name alone, so `*.rs` finds Rust files at any depth.
pub(crate) fn matches(pattern: &str, path: &str) -> bool {
    if !pattern.contains('/') {
        let name = path.rsplit('/').next().unwrap_or(path);
        return segment_matches(pattern, name);
    }
    let segments: Vec<&str> = path.split('/').collect();
    // reachable[n]: the pattern so far can consume exactly the first n segments.
    let mut reachable = vec![false; segments.len() + 1];
    if let Some(first) = reachable.first_mut() {
        *first = true;
    }
    for part in pattern.split('/') {
        let mut next = vec![false; segments.len() + 1];
        let mut spanning = false;
        for (index, slot) in next.iter_mut().enumerate() {
            let here = reachable.get(index).copied().unwrap_or(false);
            if part == "**" {
                spanning |= here;
                *slot = spanning;
            } else if let Some(previous) = index.checked_sub(1) {
                *slot = reachable.get(previous).copied().unwrap_or(false)
                    && segments
                        .get(previous)
                        .is_some_and(|segment| segment_matches(part, segment));
            }
        }
        reachable = next;
    }
    reachable.last().copied().unwrap_or(false)
}

/// Backtracks only to the last `*`, so the cost is bounded by the product of lengths.
fn segment_matches(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut at_pattern, mut at_text) = (0, 0);
    let mut resume: Option<(usize, usize)> = None;
    while let Some(character) = text.get(at_text) {
        match pattern.get(at_pattern) {
            Some('*') => {
                resume = Some((at_pattern, at_text));
                at_pattern += 1;
            }
            Some(expected) if *expected == '?' || expected == character => {
                at_pattern += 1;
                at_text += 1;
            }
            _ => match resume {
                Some((star, consumed)) => {
                    at_pattern = star + 1;
                    at_text = consumed + 1;
                    resume = Some((star, consumed + 1));
                }
                None => return false,
            },
        }
    }
    pattern
        .get(at_pattern..)
        .is_some_and(|rest| rest.iter().all(|c| *c == '*'))
}
