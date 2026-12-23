//! The order in which entries of a container are read.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use crate::budget::spread;

/// Places of a large container that are read in turn.
const BLOCKS: usize = 64;

/// Entries front to back, or rounds over evenly spread blocks so that any early stop is even.
#[derive(Clone, Debug)]
pub(crate) struct Order {
    len: usize,
    /// Blocks in reading order; empty means front to back.
    blocks: Vec<usize>,
    round: usize,
    turn: usize,
    read: usize,
}

impl Order {
    pub(crate) fn all(len: usize) -> Self {
        Self {
            len,
            blocks: Vec::new(),
            round: 0,
            turn: 0,
            read: 0,
        }
    }

    pub(crate) fn spread(len: usize) -> Self {
        Self {
            blocks: spread(len, BLOCKS),
            ..Self::all(len)
        }
    }

    pub(crate) fn read(&self) -> usize {
        self.read
    }

    pub(crate) fn left(&self) -> usize {
        self.len - self.read
    }

    pub(crate) fn is_done(&self) -> bool {
        self.read == self.len
    }

    /// The entries of a block.
    fn block(&self, block: usize) -> (usize, usize) {
        let count = self.blocks.len().max(1);
        let edge = |at: usize| usize::try_from(at as u128 * self.len as u128 / count as u128);
        (
            edge(block).unwrap_or(self.len),
            edge(block + 1).unwrap_or(self.len),
        )
    }

    pub(crate) fn next(&mut self) -> Option<usize> {
        if self.is_done() {
            return None;
        }
        if self.blocks.is_empty() {
            self.read += 1;
            return Some(self.read - 1);
        }
        loop {
            let Some(block) = self.blocks.get(self.turn).copied() else {
                self.turn = 0;
                self.round += 1;
                continue;
            };
            self.turn += 1;
            let (from, to) = self.block(block);
            if self.round < to - from {
                self.read += 1;
                // The last block is read backwards, so the very end comes first.
                let last = block + 1 == self.blocks.len();
                return Some(if last {
                    to - 1 - self.round
                } else {
                    from + self.round
                });
            }
        }
    }

    /// The parts already read and the parts left, as ranges.
    fn ranges(&self) -> Vec<((usize, usize), (usize, usize))> {
        if self.blocks.is_empty() {
            return vec![((0, self.read), (self.read, self.len))];
        }
        let mut ranges: Vec<_> = self
            .blocks
            .iter()
            .enumerate()
            .map(|(turn, block)| {
                let (from, to) = self.block(*block);
                let taken = (self.round + usize::from(turn < self.turn)).min(to - from);
                if *block + 1 == self.blocks.len() {
                    ((to - taken, to), (from, to - taken))
                } else {
                    ((from, from + taken), (from + taken, to))
                }
            })
            .collect();
        ranges.sort_unstable();
        ranges
    }

    pub(crate) fn taken(&self) -> impl Iterator<Item = usize> + use<> {
        self.ranges()
            .into_iter()
            .flat_map(|(taken, _)| taken.0..taken.1)
    }

    pub(crate) fn rest(&self) -> impl Iterator<Item = usize> + use<> {
        self.ranges()
            .into_iter()
            .flat_map(|(_, rest)| rest.0..rest.1)
    }
}
