//! Explains a failed `edit`: where the file has something like `old`, and how it differs.
//!
//! The explanation is only text for the model; nothing here chooses what is replaced.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use difference::{Difference, first_difference, first_line_difference};
use fold::{Detail, Fold, is_space};
use std::ops::Range;

mod difference;
mod fold;
mod nearest;

/// A shorter text is found in too many places once its details are left out.
const MIN_FOLDED_BYTES: usize = 4;
/// Lines shown before and after the first difference.
const AROUND: usize = 2;
/// Characters shown of one line.
const MAX_LINE_CHARS: usize = 120;
/// Bytes shown of the path.
const MAX_PATH_BYTES: usize = 120;

/// Says where `file` comes closest to `old`, which it does not contain; `None` if nowhere.
///
/// The work grows with the size of `file`, which the read limit bounds; the text is a few cut lines.
pub(super) fn explain(path: &str, file: &str, old: &str) -> Option<String> {
    let folded = Folded::new(file);
    let wanted = Fold::new(old).text();
    if wanted.len() < MIN_FOLDED_BYTES {
        return None;
    }
    let path = tail(path);
    let (lead, difference) = if let Some(at) = folded.text.find(&wanted) {
        let region = folded.bytes(file, at..at + wanted.len());
        let line = folded.line(at) + 1;
        let details = differing(file, &region, old);
        let mut lead = format!("{path} has it at line {line} with different {details}");
        let next = at + wanted.chars().next().map_or(1, char::len_utf8);
        if let Some(more) = folded.text.get(next..).and_then(|rest| rest.find(&wanted)) {
            let line = folded.line(next + more) + 1;
            lead.push_str(&format!(", and again at line {line}"));
        }
        (lead, exact(file, &region, old))
    } else {
        let place = nearest::place(&folded.text, &wanted)?;
        let difference = if old.lines().filter(|line| !line.trim().is_empty()).count() == 1 {
            let start = folded.start_in_line(file, &place, old.trim());
            let line = file.get(start..)?.lines().next()?;
            first_difference(line, old.trim()).map(|found| found.moved(start))
        } else {
            let lines = folded.line(place.start)..folded.line(place.end.saturating_sub(1)) + 1;
            first_line_difference(file, &folded.line_bytes, lines, old)
        };
        let at = folded.bytes(file, place).start;
        let difference = difference.unwrap_or(Difference {
            at,
            text: String::new(),
        });
        let line = folded.line_of_byte(difference.at) + 1;
        let lead = format!("the most similar text is near line {line} of {path}");
        (lead, difference)
    };
    let mut text = format!("old text was not found; {lead}");
    if !difference.text.is_empty() {
        text.push_str(&format!("\nfirst difference: {}", difference.text));
    }
    text.push_str(&folded.excerpt(file, difference.at));
    Some(text)
}

/// A file without its details, and where its lines begin in both forms.
struct Folded {
    text: String,
    line_starts: Vec<usize>,
    line_bytes: Vec<usize>,
}

impl Folded {
    fn new(file: &str) -> Self {
        let mut folded = Self {
            text: String::with_capacity(file.len()),
            line_starts: Vec::new(),
            line_bytes: Vec::new(),
        };
        let mut at = 0;
        for line in file.split_inclusive('\n') {
            folded.line_starts.push(folded.text.len());
            folded.line_bytes.push(at);
            folded
                .text
                .extend(Fold::new(line).map(|piece| piece.character));
            at += line.len();
        }
        folded
    }

    /// The line, from 0, that holds the folded byte `at`.
    fn line(&self, at: usize) -> usize {
        let after = self.line_starts.partition_point(|start| *start <= at);
        after.saturating_sub(1)
    }

    fn line_of_byte(&self, at: usize) -> usize {
        let after = self.line_bytes.partition_point(|start| *start <= at);
        after.saturating_sub(1)
    }

    /// The bytes of `file` that the folded `range` stands for.
    fn bytes(&self, file: &str, range: Range<usize>) -> Range<usize> {
        let line = self.line(range.start);
        let from = self.line_bytes.get(line).copied().unwrap_or(0);
        let mut at = self.line_starts.get(line).copied().unwrap_or(0);
        let mut bytes = None;
        for piece in Fold::new(file.get(from..).unwrap_or_default()) {
            if at >= range.end {
                break;
            }
            if at >= range.start {
                let start = bytes.map_or(from + piece.start, |bytes: Range<usize>| bytes.start);
                bytes = Some(start..from + piece.end);
            }
            at += piece.character.len_utf8();
        }
        bytes.unwrap_or(from..from)
    }

    /// Where one line `old` most likely begins: at `place`, or with the line of its middle.
    fn start_in_line(&self, file: &str, place: &Range<usize>, old: &str) -> usize {
        let line = self.line(place.start.midpoint(place.end));
        let line = self.line_bytes.get(line).copied().unwrap_or(0);
        let rest = |at: usize| file.get(at..).unwrap_or_default();
        let indent = rest(line).len() - rest(line).trim_start_matches(is_space).len();
        let inside = word_start(file, self.bytes(file, place.clone()).start);
        let common = |at: &usize| {
            let pairs = rest(*at).chars().zip(old.chars());
            pairs.take_while(|(left, right)| left == right).count()
        };
        // The later one wins a tie: the start of the line.
        [inside, line + indent]
            .into_iter()
            .max_by_key(common)
            .unwrap_or(line)
    }

    /// Numbered lines around the byte `at`; the number keeps them apart from lines of the host.
    fn excerpt(&self, file: &str, at: usize) -> String {
        let focus = self.line_of_byte(at);
        let first = focus.saturating_sub(AROUND);
        let lines = file.lines().enumerate().skip(first);
        let mut text = String::new();
        for (index, line) in lines.take(focus - first + AROUND + 1) {
            let start = self.line_bytes.get(index).copied().unwrap_or(0);
            let column = if index == focus {
                let before = line.get(..at.saturating_sub(start));
                before.map_or(0, |before| before.chars().count())
            } else {
                0
            };
            text.push_str(&format!("\n{:>5} | {}", index + 1, window(line, column)));
        }
        text
    }
}

/// The part of `line` around the character `column`.
fn window(line: &str, column: usize) -> String {
    let most = line.chars().count().saturating_sub(MAX_LINE_CHARS);
    let start = column.saturating_sub(MAX_LINE_CHARS / 2).min(most);
    let clean = |c: char| if c.is_control() && c != '\t' { ' ' } else { c };
    let mut rest = line.chars().skip(start);
    let shown: String = rest.by_ref().take(MAX_LINE_CHARS).map(clean).collect();
    let before = if start > 0 { "..." } else { "" };
    let after = if rest.next().is_some() { "..." } else { "" };
    format!("{before}{shown}{after}")
}

/// The end of `path`, which names the file.
fn tail(path: &str) -> String {
    let start = path.ceil_char_boundary(path.len().saturating_sub(MAX_PATH_BYTES));
    let shown = path.get(start..).unwrap_or(path);
    format!("{}{shown}", if start > 0 { "..." } else { "" })
}

/// Moves `at` back to the start of the word around it.
fn word_start(text: &str, at: usize) -> usize {
    let before = text.get(..at).unwrap_or_default();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    before.trim_end_matches(word).len()
}

/// The names of the details in which `old` and its place in the file differ.
fn differing(file: &str, region: &Range<usize>, old: &str) -> String {
    let there = file.get(region.clone()).unwrap_or_default();
    let inner = old.trim_matches(is_space);
    let mut names: Vec<&str> = Detail::ALL
        .into_iter()
        .filter(|detail| {
            let same = Fold::keeping(there, *detail).text() == Fold::keeping(inner, *detail).text();
            !same || (*detail == Detail::Whitespace && !has_edges(file, region, old))
        })
        .map(Detail::name)
        .collect();
    let last = names.pop().unwrap_or("characters");
    if names.is_empty() {
        last.to_owned()
    } else {
        format!("{} and {last}", names.join(", "))
    }
}

/// The whitespace at the start and at the end of `text`.
fn edges(text: &str) -> (&str, &str) {
    let lead = text.len() - text.trim_start_matches(is_space).len();
    let end = text.trim_end_matches(is_space).len();
    (
        text.get(..lead).unwrap_or_default(),
        text.get(end..).unwrap_or_default(),
    )
}

/// Whether the file has the outer whitespace of `old` around `region`.
fn has_edges(file: &str, region: &Range<usize>, old: &str) -> bool {
    let (lead, trail) = edges(old);
    file.get(..region.start)
        .is_some_and(|before| before.ends_with(lead))
        && file
            .get(region.end..)
            .is_some_and(|after| after.starts_with(trail))
}

/// The first difference between `old` and `region`, which are equal without their details.
fn exact(file: &str, region: &Range<usize>, old: &str) -> Difference {
    let (lead, trail) = edges(old);
    let before = file.get(..region.start).unwrap_or_default();
    let after = file.get(region.end..).unwrap_or_default();
    if !before.ends_with(lead) {
        let (_, mut there) = edges(before);
        if !lead.contains('\n') {
            there = there.rsplit('\n').next().unwrap_or_default();
        }
        return Difference::spaces(region.start, there, lead);
    }
    let there = file.get(region.clone()).unwrap_or_default();
    if let Some(found) = first_difference(there, old.trim_matches(is_space)) {
        return found.moved(region.start);
    }
    Difference::spaces(region.end, edges(after).0, trail)
}

#[cfg(test)]
mod tests;
