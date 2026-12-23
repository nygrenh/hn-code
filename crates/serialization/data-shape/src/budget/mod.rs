//! Work limits in deterministic units and the cancellation check.
use crate::prelude::*;
/// Work units between two cancellation checks; a unit is at least one byte read or value visited.
pub const CHECK_INTERVAL: u64 = 256 * 1024;
/// Fixed cost of a row on top of its bytes.
pub(crate) const ROW_COST: u64 = 32;

/// Fixed cost of a row that is only checked for its form.
pub(crate) const CHECK_COST: u64 = 12;

/// Work done for one description. Equal inputs give equal numbers on every machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Work {
    /// Bytes read by the passes that only count lines or look for unusual rows.
    pub bytes_scanned: u64,
    /// Bytes read in detail.
    pub bytes_read: u64,
    /// Lines or items read in detail.
    pub rows_read: u64,
    /// Structured values visited, including JSON tokens and the counting pass.
    pub values_visited: u64,
    /// Distinct patterns, fields and values held at the end.
    pub entries_held: u64,
    /// Calls of the cancellation check.
    pub cancel_checks: u64,
}

/// Per-phase limits. Tests shrink them to reach the sampled paths with small inputs.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    /// Newlines are counted up to this many bytes.
    pub(crate) count_bytes: u64,
    /// Detailed reading of text, in bytes plus `ROW_COST` per line.
    pub(crate) text_units: u64,
    /// Detailed reading of one JSON document, in bytes.
    pub(crate) json_bytes: u64,
    /// The search for unusual rows, in bytes plus `CHECK_COST` per row.
    pub(crate) search_units: u64,
    /// Unusual rows read in detail after the search found them.
    pub(crate) found_rows: u64,
    /// Bytes of such rows.
    pub(crate) found_bytes: u64,
    /// Structured values read in detail.
    pub(crate) values: u64,
    /// Structured values visited to count them.
    pub(crate) count_values: u64,
    /// Structured values visited to find unusual entries.
    pub(crate) search_values: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            count_bytes: 256 << 20,
            text_units: 6 << 20,
            json_bytes: 10 << 20,
            search_units: 96 << 20,
            found_rows: 512,
            found_bytes: 512 << 10,
            values: 1_250_000,
            count_values: 2_000_000,
            search_values: 1_000_000,
        }
    }
}

/// Counts work and asks the caller at bounded intervals whether to stop.
pub(crate) struct Meter<'c> {
    pub(crate) limits: Limits,
    pub(crate) work: Work,
    since_check: u64,
    cancelled: &'c mut dyn FnMut() -> bool,
}

impl<'c> Meter<'c> {
    pub(crate) fn new(limits: Limits, cancelled: &'c mut dyn FnMut() -> bool) -> Self {
        Self {
            limits,
            work: Work::default(),
            since_check: CHECK_INTERVAL,
            cancelled,
        }
    }

    /// Records work about to be done; callers split anything larger than `CHUNK`.
    #[inline]
    pub(crate) fn charge(&mut self, units: usize) -> Result<(), Error> {
        self.since_check += units as u64;
        if self.since_check >= CHECK_INTERVAL {
            self.check()
        } else {
            Ok(())
        }
    }

    #[cold]
    fn check(&mut self) -> Result<(), Error> {
        self.since_check = 0;
        self.work.cancel_checks += 1;
        if (self.cancelled)() {
            return Err(shape_err!(Cancelled, "describing data was cancelled"));
        }
        Ok(())
    }
}

/// Largest piece handled between two charges.
pub(crate) const CHUNK: usize = 64 * 1024;

/// Up to `count` starting points spread evenly over `len`, ordered start, end, then middle.
///
/// The middle comes in bit-reversed order, so stopping early still leaves an even spread.
pub(crate) fn spread(len: usize, count: usize) -> Vec<usize> {
    let count = count.min(len).max(1);
    let bits = count.next_power_of_two().trailing_zeros();
    let reversed = (0..count.next_power_of_two()).map(|at| {
        if bits == 0 {
            0
        } else {
            at.reverse_bits() >> (usize::BITS - bits)
        }
    });
    let mut order = vec![0];
    if count > 1 {
        order.push(count - 1);
    }
    order.extend(reversed.filter(|at| *at > 0 && *at + 1 < count));
    order
}

/// The part of `len` that falls to it when only `allowed` of `total` may be read.
pub(crate) fn part(len: usize, allowed: usize, total: usize) -> usize {
    if total <= allowed {
        return len;
    }
    let share = len as u128 * allowed as u128 / total.max(1) as u128;
    usize::try_from(share).unwrap_or(len)
}
