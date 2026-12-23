//! Cheap row signatures that find rows of unusual form without reading them in detail.
//!
//! A signature adds one weight per punctuation byte, number and word, so it ignores what the
//! words and numbers are. The sum has no order, which keeps the loop free of branches.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;
use std::{
    collections::HashMap,
    hash::{BuildHasherDefault, Hasher},
};

const SPACE: u8 = 0;
const SIGN: u8 = 1;
const DIGIT: u8 = 2;
const LETTER: u8 = 3;
const CLASSES: [u8; 256] = classes();
static FINE: Table = table(Detail::Fine);
static MEDIUM: Table = table(Detail::Medium);
static COARSE: Table = table(Detail::Coarse);
/// Signatures remembered per detail.
const REMEMBERED: usize = 4096;
/// Times one unusual form is read in detail.
const REPEATS: u8 = 3;

/// Weight by class of the previous byte and value of this one.
type Table = [u64; 1024];
type Seen = HashMap<u64, u8, BuildHasherDefault<Spread>>;

/// What tells two rows apart, from most to least.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Detail {
    /// Also the first letter after a number, so `5ms` and `5s` differ.
    Fine,
    /// Whether each word starts with a letter or a digit.
    Medium,
    /// Only punctuation and the number of words.
    Coarse,
}

const fn classes() -> [u8; 256] {
    let mut out = [SIGN; 256];
    let mut at = 0;
    while at < 256 {
        #[expect(clippy::indexing_slicing, reason = "const evaluation cannot use get")]
        #[expect(clippy::cast_possible_truncation, reason = "the index is below 256")]
        {
            let byte = at as u8;
            out[at] = match byte {
                b' ' | b'\t' | b'\r' | b'\n' => SPACE,
                b'0'..=b'9' => DIGIT,
                b'a'..=b'z' | b'A'..=b'Z' | 0x80.. => LETTER,
                _ => SIGN,
            };
        }
        at += 1;
    }
    out
}

const fn weight(seed: u64) -> u64 {
    let mixed = (seed + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    (mixed ^ (mixed >> 29)).wrapping_mul(0xbf58_476d_1ce4_e5b9) | 1
}

const fn table(detail: Detail) -> Table {
    let mut out = [0; 1024];
    let mut at = 0;
    while at < 1024 {
        let (before, byte) = ((at >> 8) as u8, at & 255);
        #[expect(clippy::indexing_slicing, reason = "const evaluation cannot use get")]
        let class = CLASSES[byte];
        let after_word = before == DIGIT || before == LETTER;
        let value = match (class, detail) {
            (SPACE, _) => 0,
            (SIGN, _) => weight(byte as u64),
            (_, Detail::Coarse) if !after_word => weight(300),
            (_, Detail::Coarse) => 0,
            (DIGIT, _) if !after_word => weight(301),
            (LETTER, _) if !after_word => weight(302),
            (_, Detail::Medium) => 0,
            (DIGIT, _) if before != DIGIT => weight(301),
            (LETTER, _) if before == DIGIT => weight(400 + byte as u64),
            _ => 0,
        };
        #[expect(clippy::indexing_slicing, reason = "const evaluation cannot use get")]
        {
            out[at] = value;
        }
        at += 1;
    }
    out
}

impl Detail {
    fn table(self) -> &'static Table {
        match self {
            Self::Fine => &FINE,
            Self::Medium => &MEDIUM,
            Self::Coarse => &COARSE,
        }
    }
}

/// The signature of one row.
#[inline]
pub(crate) fn signature(detail: Detail, row: &[u8]) -> u64 {
    let table = detail.table();
    let (mut sum, mut before) = (0u64, SPACE);
    for byte in row {
        let at = (usize::from(before & 3) << 8) | usize::from(*byte);
        sum = sum.wrapping_add(table.get(at).copied().unwrap_or_default());
        before = CLASSES.get(usize::from(*byte)).copied().unwrap_or_default();
    }
    sum
}

/// Signature sums are already mixed, so the map needs no further hashing.
#[derive(Default)]
pub(crate) struct Spread(u64);

impl Hasher for Spread {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_u64(u64::from(*byte));
        }
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0 ^ value ^ (value >> 31)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

struct Learned {
    detail: Detail,
    seen: Seen,
    late: u64,
}

/// Learns the usual signatures from rows read in detail, then tells unusual rows apart.
pub(crate) struct Novelty {
    learned: [Learned; 3],
    rows: u64,
    late_rows: u64,
    chosen: usize,
    last: Option<u64>,
}

impl Novelty {
    pub(crate) fn new() -> Self {
        let empty = |detail| Learned {
            detail,
            seen: Seen::default(),
            late: 0,
        };
        Self {
            learned: [
                empty(Detail::Fine),
                empty(Detail::Medium),
                empty(Detail::Coarse),
            ],
            rows: 0,
            late_rows: 0,
            chosen: 0,
            last: None,
        }
    }

    /// Learns a row; `late` rows also measure how often new signatures still appear.
    pub(crate) fn learn(&mut self, late: bool, mut signature_of: impl FnMut(Detail) -> u64) {
        self.rows += 1;
        self.late_rows += u64::from(late);
        for learned in &mut self.learned {
            if learned.seen.len() < REMEMBERED
                && learned
                    .seen
                    .insert(signature_of(learned.detail), REPEATS)
                    .is_none()
            {
                learned.late += u64::from(late);
            }
        }
    }

    /// Picks the finest detail at which usual rows repeat; `None` if every row looks different.
    pub(crate) fn choose(&mut self) -> Option<Detail> {
        let allowed = 2 + self.late_rows / 256;
        self.chosen = self
            .learned
            .iter()
            .position(|l| l.seen.len() < REMEMBERED && l.late <= allowed)?;
        self.learned.get(self.chosen).map(|l| l.detail)
    }

    /// Whether a row with this signature is unusual and worth reading in detail.
    #[inline]
    pub(crate) fn is_unusual(&mut self, signature: u64) -> bool {
        if self.last == Some(signature) {
            return false;
        }
        let Some(learned) = self.learned.get_mut(self.chosen) else {
            return false;
        };
        let reads = learned.seen.entry(signature).or_insert(0);
        if *reads < REPEATS {
            *reads += 1;
            return true;
        }
        self.last = Some(signature);
        false
    }
}
