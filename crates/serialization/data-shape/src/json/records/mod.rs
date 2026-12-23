//! The repeated records of a large document, read at spread-out places.
use crate::prelude::*;
use crate::{
    budget::{CHUNK, part, spread},
    json::{
        collect::Collect,
        scan::{End, Sink, scan},
    },
    shapes::{Id, SINK, Shapes},
    signature::{Novelty, signature},
};
use memchr::memmem::Finder;

/// Places read after the start of a large document.
const BLOCKS: usize = 32;
/// Records needed before a container counts as the list of records.
const MIN_RECORDS: u64 = 8;

/// The repeated records of a large document.
pub(super) struct Records<'t> {
    text: &'t str,
    /// From the opening brace to the first key, exactly as this document writes it.
    marker: Finder<'t>,
    node: Id,
    /// Records must share at least half of these fields to be merged.
    known: Vec<Box<str>>,
}

/// Counts how many known fields a value has at its top level.
struct Known<'k> {
    names: &'k [Box<str>],
    depth: usize,
    found: usize,
}

impl Sink for Known<'_> {
    fn key(&mut self, raw: &str) {
        if self.depth == 1 && self.names.iter().any(|name| **name == *raw) {
            self.found += 1;
        }
    }

    fn open(&mut self, _dict: bool, _at: usize) {
        self.depth += 1;
    }

    fn close(&mut self, _len: usize) {
        self.depth -= 1;
    }
}

/// Finds the outermost container that is still open and holds many dicts.
pub(super) fn records<'t>(text: &'t str, collect: &Collect<'_>) -> Option<Records<'t>> {
    for frame in &collect.frames {
        let shape = collect.shapes.get(frame.node)?;
        let Some(node) = (if frame.dict { shape.any } else { shape.item }) else {
            continue;
        };
        let record = collect.shapes.get(node)?;
        if node == SINK || record.dicts < MIN_RECORDS || record.fields.is_empty() {
            continue;
        }
        let from = frame.first_dict?;
        let key = from + memchr::memchr(b'"', text.as_bytes().get(from..)?.get(..CHUNK)?)? + 1;
        let end = key + memchr::memchr(b'"', text.as_bytes().get(key..)?.get(..CHUNK)?)? + 1;
        let known = record.fields.iter().filter_map(|field| {
            let present = collect.shapes.get(field.shape)?.present;
            (present >= record.read_dicts).then(|| field.name.clone())
        });
        return Some(Records {
            text,
            marker: Finder::new(text.as_bytes().get(from..end)?),
            node,
            known: known.collect(),
        });
    }
    None
}

/// Bytes between two places that were not read in detail.
type Gaps = Vec<(usize, usize)>;

impl Records<'_> {
    /// The next record start in a range, searched in charged pieces.
    fn next(
        &self,
        mut from: usize,
        to: usize,
        meter: &mut Meter<'_>,
    ) -> Result<Option<usize>, Error> {
        let bytes = self.text.as_bytes();
        while from < to {
            let end = (from + CHUNK + self.marker.needle().len()).min(to);
            let part = bytes.get(from..end).unwrap_or_default();
            let found = self.marker.find(part);
            let passed = found.unwrap_or(part.len());
            meter.work.bytes_scanned += passed as u64;
            meter.charge(passed + 1)?;
            if let Some(found) = found {
                return Ok(Some(from + found));
            }
            from += CHUNK;
        }
        Ok(None)
    }

    /// Adds the value at `at` if it is a whole record like the others; returns its end.
    fn add(
        &self,
        shapes: &mut Shapes,
        at: usize,
        limit: usize,
        meter: &mut Meter<'_>,
    ) -> Result<Option<usize>, Error> {
        let mut known = Known {
            names: &self.known,
            depth: 0,
            found: 0,
        };
        let End::Done(end) = scan(self.text, at, limit, meter, &mut known)? else {
            return Ok(None);
        };
        if known.found * 2 >= self.known.len() {
            let row = self.text.get(at..end).unwrap_or_default();
            scan(
                row,
                0,
                row.len(),
                meter,
                &mut Collect::new(shapes, self.node),
            )?;
        }
        meter.work.rows_read += 1;
        Ok(Some(end))
    }

    /// Reads records from places spread over the rest; returns bytes read, places and gaps.
    pub(super) fn sample(
        &self,
        shapes: &mut Shapes,
        start: usize,
        budget: usize,
        meter: &mut Meter<'_>,
        novelty: &mut Novelty,
    ) -> Result<(usize, usize, Gaps), Error> {
        let size = self.text.len();
        let share = (budget - start) / BLOCKS;
        let step = (size - start) / BLOCKS;
        let (mut read, mut places, mut done) = (start, 0, Vec::new());
        for (turn, block) in spread(BLOCKS, BLOCKS).into_iter().enumerate() {
            let last = block + 1 == BLOCKS;
            let from = if last {
                size - share.min(step)
            } else {
                start + block * step
            };
            let stop = if last {
                size
            } else {
                (from + share).min(from + step)
            };
            let Some(first) = self.next(from, stop, meter)? else {
                continue;
            };
            let mut at = first;
            while at < stop {
                let limit = (at + (budget - read.min(budget))).min(size);
                let Some(end) = self.add(shapes, at, limit, meter)? else {
                    break;
                };
                read += end - at;
                let Some(next) = self.next(end, stop, meter)? else {
                    at = end;
                    break;
                };
                // Up to the next record, as the search sees it.
                let row = self.text.as_bytes().get(at..next).unwrap_or_default();
                novelty.learn(turn >= BLOCKS / 2, |detail| signature(detail, row));
                at = next;
            }
            if at > first {
                places += 1;
                done.push((first, at));
            }
        }
        done.sort_unstable();
        let mut gaps = Vec::new();
        let mut from = start;
        for (first, end) in done {
            if first > from {
                gaps.push((from, first));
            }
            from = from.max(end);
        }
        gaps.push((from, size));
        Ok((read, places, gaps))
    }

    /// Looks through the gaps for records of unusual form; returns the share checked in percent.
    pub(super) fn search(
        &self,
        shapes: &mut Shapes,
        gaps: &Gaps,
        meter: &mut Meter<'_>,
        novelty: &mut Novelty,
    ) -> Result<Option<u64>, Error> {
        let Some(detail) = novelty.choose() else {
            return Ok(None);
        };
        let total: usize = gaps.iter().map(|(from, to)| to - from).sum();
        let allowed = usize::try_from(meter.limits.search_units).unwrap_or(usize::MAX) / 3 * 2;
        let (mut checked, mut rows, mut bytes) = (0, 0, 0);
        for (from, to) in gaps {
            // An even share of every gap, so a huge document is still checked all over.
            let to = from + part(to - from, allowed, total);
            let mut start = self.next(*from, to, meter)?;
            while let Some(at) = start {
                let next = self.next(at + 1, to, meter)?;
                let row = self
                    .text
                    .as_bytes()
                    .get(at..next.unwrap_or(to))
                    .unwrap_or_default();
                meter.work.bytes_scanned += row.len() as u64;
                if novelty.is_unusual(signature(detail, row)) {
                    let room = meter.limits.found_bytes.saturating_sub(bytes);
                    if rows == meter.limits.found_rows || room == 0 {
                        return Ok(None);
                    }
                    let limit = at + usize::try_from(room).unwrap_or(usize::MAX);
                    let end = self.add(shapes, at, limit.min(self.text.len()), meter)?;
                    rows += 1;
                    bytes += end.unwrap_or(limit).saturating_sub(at) as u64;
                }
                start = next;
            }
            checked += to - from;
        }
        Ok(Some(
            (checked as u64 * 100)
                .checked_div(total as u64)
                .unwrap_or(100),
        ))
    }
}
