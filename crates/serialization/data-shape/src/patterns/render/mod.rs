//! Chooses which line patterns to show and writes them.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;
use crate::{
    output::Style,
    patterns::{Family, Patterns},
};
use std::collections::{HashMap, HashSet};

/// Patterns with the same start before they are shown as one.
const FAMILY_PATTERNS: u64 = 4;
/// How much more a line with a result or problem counts when space is short.
const SIGNAL_WEIGHT: u64 = 16;

/// One line of output before the choice of what fits.
struct Entry {
    count: u64,
    rank: u64,
    signal: bool,
    first: super::Place,
    text: String,
}

impl Patterns {
    /// The patterns in at most about `limit` bytes; what does not fit is counted.
    pub(crate) fn render(&self, style: Style, limit: usize) -> String {
        let limit = limit.saturating_sub(160);
        let mut entries = self.entries(style);
        entries.sort_by_key(|e| (std::cmp::Reverse(e.rank), e.first));
        let total: usize = entries.iter().map(|e| e.text.len()).sum();
        let mut out = String::new();
        if total <= limit {
            entries.iter().for_each(|e| out.push_str(&e.text));
        } else {
            let mut used = 0;
            let mut fits = |entry: &Entry, limit: usize| {
                let fits = used + entry.text.len() <= limit;
                used += if fits { entry.text.len() } else { 0 };
                fits
            };
            let head = entries
                .iter()
                .take_while(|e| fits(e, limit * 2 / 3))
                .count();
            let mut rest = entries.split_off(head);
            // Then the rarest, so that odd lines are not crowded out by common ones.
            rest.sort_by_key(|e| (!e.signal, e.count, e.first));
            let (mut rare, hidden): (Vec<_>, Vec<_>) =
                rest.into_iter().partition(|e| fits(e, limit));
            rare.sort_by_key(|e| e.first);
            entries.iter().for_each(|e| out.push_str(&e.text));
            let lines = hidden.iter().map(|e| e.count).sum();
            let lines = style.count(lines, "lines").replace("x ", " ");
            out.push_str(&format!(
                "  NOT SHOWN: {} more patterns, {lines}\n",
                hidden.len()
            ));
            rare.iter().for_each(|e| out.push_str(&e.text));
        }
        for (count, text) in [
            (self.unsorted, "of further kinds, NOT SHOWN"),
            (self.blank, "blank"),
            (
                self.long,
                "longer than 4096 bytes, only their start compared",
            ),
        ] {
            if count > 0 {
                out.push_str(&format!("  {}\n", style.count(count, text)));
            }
        }
        out
    }

    fn entries(&self, style: Style) -> Vec<Entry> {
        let mut families: Vec<Family> = self.families.clone();
        let prose = self.prose();
        let mut entries = Vec::new();
        for group in &self.groups {
            let signal = group.signal();
            if signal || !prose.contains(&group.family) {
                let text = group.render(style);
                let rank = group
                    .count
                    .saturating_mul(if signal { SIGNAL_WEIGHT } else { 1 });
                entries.push(Entry {
                    count: group.count,
                    rank,
                    signal,
                    first: group.first,
                    text,
                });
            } else if let Some(family) = families.iter_mut().find(|f| f.key == group.family) {
                family.count += group.count;
                family.patterns += 1;
                if group.first < family.first {
                    family.first = group.first;
                    family.sample.clone_from(&group.sample);
                }
            } else {
                families.push(Family {
                    key: group.family,
                    count: group.count,
                    patterns: 1,
                    first: group.first,
                    sample: group.sample.clone(),
                    start: super::start_of(&group.sample).into(),
                    signal: None,
                });
            }
        }
        entries.extend(families.iter().map(|family| Entry {
            count: family.count,
            rank: family.count.saturating_mul(if family.signal.is_some() {
                SIGNAL_WEIGHT
            } else {
                1
            }),
            signal: family.signal.is_some(),
            first: family.first,
            text: family.render(style),
        }));
        entries
    }

    /// Starts that many patterns share and none dominates, as in prose.
    fn prose(&self) -> HashSet<u64> {
        let mut starts: HashMap<u64, (u64, u64, u64)> = HashMap::new();
        for group in self.groups.iter().filter(|g| !g.signal()) {
            let (patterns, lines, most) = starts.entry(group.family).or_default();
            *patterns += 1;
            *lines += group.count;
            *most = group.count.max(*most);
        }
        starts.retain(|_, (patterns, lines, most)| {
            *patterns >= FAMILY_PATTERNS && *most * 2 < *lines
        });
        starts.into_keys().collect()
    }
}
