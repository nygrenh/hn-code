//! The path globs of allow-rules, in time bounded by pattern × path length.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

/// Matches a `/`-separated path. `*` and `?` stay within a segment, a whole `**`
/// segment spans any number of segments, and a path with a `..` segment never matches.
pub(crate) fn path_matches(pattern: &str, path: &str) -> bool {
    let segments: Vec<&str> = path.split('/').collect();
    if segments.contains(&"..") {
        return false;
    }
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

/// Linear backtracking over the last `*`, so the cost is bounded by the product of lengths.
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
        .is_some_and(|rest| rest.iter().all(|character| *character == '*'))
}
