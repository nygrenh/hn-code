//! What the UI thread is busy with, readable from the watchdog thread.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// The word packs the work code above the start time in microseconds; 0 is idle.
const SINCE_BITS: u32 = 56;
const SINCE_MASK: u64 = (1 << SINCE_BITS) - 1;

/// A part of the UI thread's work that can stall it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Work {
    Update,
    View,
    Layout,
    Event,
    Draw,
}

impl Work {
    const fn code(self) -> u64 {
        match self {
            Self::Update => 1,
            Self::View => 2,
            Self::Layout => 3,
            Self::Event => 4,
            Self::Draw => 5,
        }
    }

    const fn from_code(code: u64) -> Option<Self> {
        match code {
            1 => Some(Self::Update),
            2 => Some(Self::View),
            3 => Some(Self::Layout),
            4 => Some(Self::Event),
            5 => Some(Self::Draw),
            _ => None,
        }
    }
}

/// Work in progress, with its start since the heartbeat's epoch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Beat {
    pub(crate) work: Work,
    pub(crate) since: Duration,
}

#[derive(Debug)]
struct Shared {
    epoch: Instant,
    word: AtomicU64,
}

#[derive(Clone, Debug)]
pub(crate) struct Heartbeat(Arc<Shared>);

impl Default for Heartbeat {
    fn default() -> Self {
        Self(Arc::new(Shared {
            epoch: Instant::now(),
            word: AtomicU64::new(0),
        }))
    }
}

impl Heartbeat {
    /// Marks `work` as running until the guard drops.
    pub(crate) fn enter(&self, work: Work) -> Entered {
        let since = u64::try_from(self.now().as_micros()).unwrap_or(SINCE_MASK);
        let word = (work.code() << SINCE_BITS) | (since & SINCE_MASK);
        Entered {
            previous: self.0.word.swap(word, Ordering::Relaxed),
            beat: self.clone(),
        }
    }

    pub(crate) fn now(&self) -> Duration {
        self.0.epoch.elapsed()
    }

    pub(crate) fn read(&self) -> Option<Beat> {
        let word = self.0.word.load(Ordering::Relaxed);
        Some(Beat {
            work: Work::from_code(word >> SINCE_BITS)?,
            since: Duration::from_micros(word & SINCE_MASK),
        })
    }
}

/// Restores the enclosing work, or idle.
#[derive(Debug)]
#[must_use = "the work ends when this drops"]
pub(crate) struct Entered {
    beat: Heartbeat,
    previous: u64,
}

impl Drop for Entered {
    fn drop(&mut self) {
        self.beat.0.word.store(self.previous, Ordering::Relaxed);
    }
}
