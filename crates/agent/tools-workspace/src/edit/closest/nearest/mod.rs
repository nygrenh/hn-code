//! Finding the part of a folded file that shares the most with a folded text.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use std::{cmp::Reverse, collections::HashMap, ops::Range};

/// Shorter texts are similar to too much.
const MIN_BYTES: usize = 8;
/// Only this much of the start of a long text is compared.
const MAX_BYTES: usize = 16 * 1024;
/// The most of the text's three-byte parts that a similar place lacks, in percent.
const MAX_LACKING: usize = 30;
/// One changed character touches this many parts, which a short text may lack as well.
const ONE_CHANGE: usize = 3;
/// Three-byte parts are counted by a hash of this many bits.
const HASH_BITS: u32 = 16;

/// Returns the range of `file` most like `wanted`, if any is close.
///
/// Takes one pass over `file`: a window as long as `wanted` counts the parts both have.
pub(super) fn place(file: &str, wanted: &str) -> Option<Range<usize>> {
    let wanted = wanted
        .get(..wanted.floor_char_boundary(MAX_BYTES))
        .unwrap_or(wanted);
    if wanted.len() < MIN_BYTES {
        return None;
    }
    let sought: Vec<usize> = parts(wanted).collect();
    let mut missing = vec![0_i32; 1 << HASH_BITS];
    for part in &sought {
        if let Some(count) = missing.get_mut(*part) {
            *count += 1;
        }
    }
    let (mut shared, mut best, mut best_end) = (0_usize, 0, 0);
    let mut leaving = parts(file);
    for (at, part) in parts(file).enumerate() {
        if let Some(count) = missing.get_mut(part) {
            shared += usize::from(*count > 0);
            *count -= 1;
        }
        if at >= sought.len()
            && let Some(count) = leaving.next().and_then(|part| missing.get_mut(part))
        {
            *count += 1;
            shared -= usize::from(*count > 0);
        }
        if shared > best {
            (best, best_end) = (shared, at + 1);
        }
    }
    let lacking = sought.len() - best;
    if lacking > ONE_CHANGE.max(sought.len() * MAX_LACKING / 100) {
        return None;
    }
    let window = best_end.saturating_sub(sought.len())..best_end;
    let start = aligned(file, &sought, window);
    Some(start..(start + wanted.len()).min(file.len()))
}

/// Where the text would begin if its longest unchanged part lies on that of `window`.
fn aligned(file: &str, sought: &[usize], window: Range<usize>) -> usize {
    // Parts that occur twice in the text say nothing about where it begins.
    let mut positions: HashMap<usize, Option<usize>> = HashMap::new();
    for (at, part) in sought.iter().enumerate() {
        positions
            .entry(*part)
            .and_modify(|known| *known = None)
            .or_insert(Some(at));
    }
    let mut votes: HashMap<usize, usize> = HashMap::new();
    let first = window.start;
    for (at, part) in parts(file).enumerate().take(window.end).skip(first) {
        if let Some(Some(inside)) = positions.get(&part) {
            *votes.entry(at.saturating_sub(*inside)).or_default() += 1;
        }
    }
    votes
        .into_iter()
        .max_by_key(|(start, count)| (*count, Reverse(*start)))
        .map_or(first, |(start, _)| start)
}

/// The hash of every three neighbouring bytes.
fn parts(text: &str) -> impl Iterator<Item = usize> {
    text.as_bytes().windows(3).map(|part| {
        let number = part
            .iter()
            .fold(0_u32, |number, byte| number << 8 | u32::from(*byte));
        (number.wrapping_mul(0x9E37_79B1) >> (u32::BITS - HASH_BITS)) as usize
    })
}
