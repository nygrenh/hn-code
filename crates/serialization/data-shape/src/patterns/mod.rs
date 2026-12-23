//! Groups lines with the same punctuation and counts what each column holds.
use crate::prelude::*;
use crate::{
    form::{
        Level, clip,
        words::{is_signal, known_word},
    },
    tally::{KINDS, Tally},
};
use std::collections::HashMap;

mod group;
mod render;
mod split;

use split::{Split, separators};

/// Bytes of a line that are described.
pub(crate) const LINE_BYTES: usize = 4096;
/// Patterns held with their columns; later ones are only counted by how they start.
const MAX_GROUPS: usize = 256;
/// Patterns whose columns get room for many different values.
const WIDE_GROUPS: usize = 48;
const NARROW_KINDS: usize = 4;
/// Groups of lines that only share their start.
const MAX_FAMILIES: usize = 64;
const SAMPLE_BYTES: usize = 120;

/// Where a row is: a line or item number, or a byte offset if lines were not counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Place {
    Line(u64),
    Item(u64),
    Byte(u64),
}

impl std::fmt::Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Line(at) => write!(f, "line {at}"),
            Self::Item(at) => write!(f, "item [{at}]"),
            Self::Byte(at) => write!(f, "at byte {at}"),
        }
    }
}

struct Group {
    count: u64,
    first: Place,
    sample: Box<str>,
    separators: Vec<Box<str>>,
    columns: Vec<Tally>,
    cut: bool,
    family: u64,
}

/// Lines that only share their indentation and the form of their first word.
#[derive(Clone)]
struct Family {
    key: u64,
    count: u64,
    patterns: u64,
    first: Place,
    sample: Box<str>,
    start: Box<str>,
    /// Holds a word such as `error`.
    signal: Option<&'static str>,
}

/// All lines read so far; every line is counted in exactly one place.
#[derive(Default)]
pub(crate) struct Patterns {
    groups: Vec<Group>,
    index: HashMap<u64, usize>,
    families: Vec<Family>,
    pub(crate) lines: u64,
    blank: u64,
    /// Lines beyond all limits.
    unsorted: u64,
    /// Lines of which only the start was compared.
    pub(crate) long: u64,
}

impl Patterns {
    /// Distinct things held, for the memory bound.
    pub(crate) fn held(&self) -> u64 {
        let kinds = |g: &Group| g.columns.iter().map(|c| c.kinds.len()).sum::<usize>() + 1;
        (self.groups.iter().map(kinds).sum::<usize>() + self.families.len()) as u64
    }

    pub(crate) fn add(&mut self, place: Place, line: &str) {
        self.lines += 1;
        let whole = line;
        let (line, long) = clip(line, LINE_BYTES);
        self.long += u64::from(long);
        let mut split = Split::default();
        split.tokens.reserve(16);
        split.read(line);
        if split.tokens.is_empty() && line.trim().is_empty() {
            self.blank += 1;
            return;
        }
        let at = match self.index.get(&split.key) {
            Some(at) => *at,
            None if self.groups.len() >= MAX_GROUPS => {
                self.add_family(place, whole, &split);
                return;
            }
            None => self.add_group(place, whole, &split),
        };
        let Some(group) = self.groups.get_mut(at) else {
            return;
        };
        group.count += 1;
        group.first = group.first.min(place);
        for (column, token) in group.columns.iter_mut().zip(&split.tokens) {
            column.add(token);
        }
    }

    fn add_group(&mut self, place: Place, line: &str, split: &Split<'_>) -> usize {
        let at = self.groups.len();
        let kinds = if at < WIDE_GROUPS {
            KINDS
        } else {
            NARROW_KINDS
        };
        self.groups.push(Group {
            count: 0,
            first: place,
            sample: sample(line),
            separators: separators(clip(line, LINE_BYTES).0),
            columns: vec![Tally::new(Level::Mask, kinds); split.tokens.len()],
            cut: split.cut,
            family: family_key(&start_of(line), None),
        });
        self.index.insert(split.key, at);
        at
    }

    fn add_family(&mut self, place: Place, line: &str, split: &Split<'_>) {
        let signal = split
            .tokens
            .iter()
            .filter_map(|t| known_word(t))
            .find(|w| is_signal(w));
        let start = start_of(line);
        let key = family_key(&start, signal);
        if let Some(family) = self.families.iter_mut().find(|f| f.key == key) {
            family.count += 1;
            family.first = family.first.min(place);
        } else if self.families.len() < MAX_FAMILIES {
            let sample = sample(line);
            let start = start.into();
            self.families.push(Family {
                key,
                count: 1,
                patterns: 0,
                first: place,
                sample,
                start,
                signal,
            });
        } else {
            self.unsorted += 1;
        }
    }
}

/// The start of a line, and also the end of a very long one.
fn sample(line: &str) -> Box<str> {
    let (text, cut) = clip(line.trim_end(), SAMPLE_BYTES);
    if !cut {
        return text.into();
    }
    if line.len() <= LINE_BYTES {
        return format!("{text}...").into();
    }
    let (start, _) = clip(text, SAMPLE_BYTES * 2 / 3);
    let end = line.ceil_char_boundary(line.len() - SAMPLE_BYTES / 3);
    format!("{start} ... {}", line.get(end..).unwrap_or_default()).into()
}

fn family_key(start: &str, signal: Option<&str>) -> u64 {
    let mut hash = Hash::new();
    start
        .bytes()
        .chain([0])
        .chain(signal.unwrap_or_default().bytes())
        .for_each(|b| hash.byte(b));
    hash.finish()
}

/// Indentation and the form of the first word.
fn start_of(line: &str) -> String {
    let (line, _) = clip(line, LINE_BYTES);
    let rest = line.trim_start();
    let word = rest
        .split(|c: char| c.is_whitespace() || "=,;|\"()[]{}".contains(c))
        .next();
    let mut first = Tally::new(Level::Form, 1);
    first.add(word.unwrap_or_default());
    let form = first
        .kinds
        .first()
        .map(|kind| kind.text.to_string())
        .unwrap_or_default();
    let (indent, _) = clip(line.get(..line.len() - rest.len()).unwrap_or_default(), 16);
    format!("{indent}{form}")
}
