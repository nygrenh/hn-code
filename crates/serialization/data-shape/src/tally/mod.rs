//! Counts of distinct texts in bounded memory: when there are too many, similar ones merge.
use crate::prelude::*;

use crate::form::{Level, class_pattern, emit};

/// Distinct texts shown before a column is summarised.
pub(crate) const SHOWN: usize = 6;
/// Distinct texts held before they are merged by a coarser form.
pub(crate) const KINDS: usize = 16;

/// Longest word form that is worth showing.
const FORM_BYTES: usize = 12;

#[derive(Clone, Debug)]
pub(crate) struct Kind {
    key: u64,
    pub(crate) count: u64,
    /// The text at the tally's level.
    pub(crate) text: Box<str>,
    /// The first original text of this kind, cut to a token.
    pub(crate) example: Option<Box<str>>,
}

/// Distinct texts with counts; every added text is counted in exactly one kind.
#[derive(Clone, Debug)]
pub(crate) struct Tally {
    pub(crate) level: Level,
    pub(crate) kinds: Vec<Kind>,
    cap: usize,
    recent: usize,
}

fn key_of(level: Level, text: &str) -> u64 {
    let mut hash = Hash::new();
    emit(level, text, |byte| hash.byte(byte));
    hash.finish()
}

fn text_at(level: Level, text: &str) -> Box<str> {
    let mut bytes = Vec::with_capacity(text.len().min(64));
    emit(level, text, |byte| bytes.push(byte));
    String::from_utf8_lossy(&bytes).into()
}

impl Tally {
    pub(crate) fn new(level: Level, cap: usize) -> Self {
        Self {
            level,
            kinds: Vec::new(),
            cap,
            recent: 0,
        }
    }

    pub(crate) fn add(&mut self, text: &str) {
        loop {
            let key = key_of(self.level, text);
            if let Some(kind) = self.kinds.get_mut(self.recent)
                && kind.key == key
            {
                kind.count += 1;
                return;
            }
            if let Some(at) = self.kinds.iter().position(|kind| kind.key == key) {
                self.recent = at;
                if let Some(kind) = self.kinds.get_mut(at) {
                    kind.count += 1;
                }
                return;
            }
            if self.kinds.len() < self.cap || self.level == Level::Class {
                let example = (self.level > Level::Raw).then(|| text_at(Level::Raw, text));
                let text = text_at(self.level, text);
                self.kinds.push(Kind {
                    key,
                    count: 1,
                    text,
                    example,
                });
                return;
            }
            self.promote();
        }
    }

    /// Merges kinds that look alike at the next coarser level.
    pub(crate) fn promote(&mut self) {
        if self.level == Level::Class {
            return;
        }
        self.level = self.level.next();
        for kind in std::mem::take(&mut self.kinds) {
            self.absorb(kind);
        }
        self.recent = 0;
    }

    fn absorb(&mut self, kind: Kind) {
        let key = key_of(self.level, &kind.text);
        if let Some(same) = self.kinds.iter_mut().find(|k| k.key == key) {
            same.count += kind.count;
            return;
        }
        let text = text_at(self.level, &kind.text);
        self.kinds.push(Kind {
            key,
            count: kind.count,
            text,
            example: kind.example.or(Some(kind.text)),
        });
    }

    /// Adds everything counted by `other`.
    pub(crate) fn merge(&mut self, other: &Self) {
        while self.level < other.level {
            self.promote();
        }
        let mut other = other.clone();
        while other.level < self.level {
            other.promote();
        }
        for kind in other.kinds {
            if let Some(same) = self.kinds.iter_mut().find(|k| k.key == kind.key) {
                same.count += kind.count;
            } else {
                self.kinds.push(kind);
            }
        }
        while self.kinds.len() > self.cap && self.level < Level::Class {
            self.promote();
        }
    }

    /// Whether word forms show something odd: short, and one of them rare or of another class.
    fn tells_more_than_classes(&self) -> bool {
        let mut classes = self.clone();
        classes.promote();
        let rarest = self
            .kinds
            .iter()
            .map(|kind| kind.count)
            .min()
            .unwrap_or_default();
        self.kinds.iter().all(|kind| kind.text.len() <= FORM_BYTES)
            && (classes.kinds.len() > 1 || rarest * 50 < self.total())
    }

    pub(crate) fn total(&self) -> u64 {
        self.kinds.iter().map(|kind| kind.count).sum()
    }

    /// Kinds from common to rare.
    pub(crate) fn sorted(&self) -> Vec<&Kind> {
        let mut kinds: Vec<&Kind> = self.kinds.iter().collect();
        kinds.sort_by_key(|kind| std::cmp::Reverse(kind.count));
        kinds
    }

    /// At most `SHOWN` kinds, merging as far as needed so a rare form stays visible.
    pub(crate) fn view(&self) -> Self {
        let mut view = self.clone();
        while view.kinds.len() > SHOWN && view.level < Level::Class {
            view.promote();
        }
        // Long forms only tell how many words there are.
        if view.level == Level::Form && !view.tells_more_than_classes() {
            view.promote();
        }
        view
    }
}

/// How a kind reads inside a line pattern.
pub(crate) fn pattern_text(level: Level, text: &str) -> &str {
    if level == Level::Class {
        class_pattern(text)
    } else {
        text
    }
}
