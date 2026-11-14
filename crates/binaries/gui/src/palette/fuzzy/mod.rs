//! Subsequence fuzzy matching with word-start and consecutive bonuses. Pure.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::cmp::Reverse;

const MATCH: i32 = 10;
const WORD_START: i32 = 12;
const CONSECUTIVE: i32 = 9;
const GAP: i32 = 2;
const LEAD_MAX: i32 = 6;

/// A best match position and the previous match's position.
type Cell = Option<(i32, usize)>;

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn to_i32(v: usize) -> i32 {
    i32::try_from(v).unwrap_or(i32::MAX)
}

fn word_start(raw: &[char], j: usize) -> bool {
    let Some(prev) = j.checked_sub(1).and_then(|p| raw.get(p)) else {
        return true;
    };
    let here = raw.get(j).is_some_and(|c| c.is_uppercase());
    !prev.is_alphanumeric() || (prev.is_lowercase() && here)
}

/// Best-scoring subsequence match of `query` in `text`, case-insensitive.
/// Returns the score and the matched char indices.
pub(crate) fn fuzzy(query: &str, text: &str) -> Option<(i32, Vec<usize>)> {
    let q: Vec<char> = query.trim().chars().map(lower).collect();
    if q.is_empty() {
        return Some((0, vec![]));
    }
    let raw: Vec<char> = text.chars().collect();
    let t: Vec<char> = raw.iter().copied().map(lower).collect();
    let (n, m) = (q.len(), t.len());
    if n > m {
        return None;
    }
    let bonus = |j: usize| MATCH + if word_start(&raw, j) { WORD_START } else { 0 };
    // dp[i][j]: best score with q[i] matched at t[j], plus the previous match position.
    let mut dp: Vec<Vec<Cell>> = Vec::with_capacity(n);
    for (i, qc) in q.iter().enumerate() {
        let prev = dp.last();
        let row: Vec<Cell> = t
            .iter()
            .enumerate()
            .map(|(j, tc)| {
                if j < i || tc != qc {
                    return None;
                }
                let Some(prev) = prev else {
                    return Some((bonus(j) - to_i32(j).min(LEAD_MAX), usize::MAX));
                };
                prev.iter()
                    .enumerate()
                    .take(j)
                    .skip(i.saturating_sub(1))
                    .filter_map(|(k, cell)| {
                        let (s, _) = (*cell)?;
                        let link = if k + 1 == j {
                            CONSECUTIVE
                        } else {
                            GAP.saturating_mul(to_i32(j - k - 1)).saturating_neg()
                        };
                        Some((s.saturating_add(bonus(j)).saturating_add(link), k))
                    })
                    .max_by_key(|&(s, k)| (s, Reverse(k)))
            })
            .collect();
        dp.push(row);
    }
    let (mut j, (score, _)) = dp
        .last()?
        .iter()
        .enumerate()
        .filter_map(|(j, c)| c.map(|v| (j, v)))
        .max_by_key(|&(j, (s, _))| (s, Reverse(j)))?;
    let mut idx = vec![j];
    for row in dp.iter().skip(1).rev() {
        j = row.get(j).copied().flatten()?.1;
        idx.push(j);
    }
    idx.reverse();
    // Shorter titles win ties.
    Some((score.saturating_sub(to_i32(m - n) / 4), idx))
}
