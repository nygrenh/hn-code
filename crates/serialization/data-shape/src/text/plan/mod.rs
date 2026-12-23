//! Decides which lines are read in detail, and looks through the others for unusual ones.
use crate::prelude::*;
use crate::{
    budget::{CHECK_COST, CHUNK, ROW_COST, part, spread},
    patterns::Place,
    signature::{Novelty, signature},
    text::lines::Rows,
};
use memchr::{memchr, memchr_iter};

/// Places of a large text that are read in detail.
const BLOCKS: usize = 64;

/// Line count and the lines before each chunk, for exact line numbers.
pub(crate) struct Lines {
    /// `None` if the text is too large to count.
    pub(crate) total: Option<u64>,
    before: Vec<u64>,
}

/// How much was read.
pub(crate) struct Reading {
    pub(crate) sampled: bool,
    pub(crate) bytes: u64,
    /// Share of the other lines checked for unusual form, in percent.
    pub(crate) searched: Option<u64>,
}

impl Lines {
    pub(crate) fn count(text: &str, meter: &mut Meter<'_>) -> Result<Self, Error> {
        if text.len() as u64 > meter.limits.count_bytes {
            return Ok(Self {
                total: None,
                before: Vec::new(),
            });
        }
        let (mut before, mut total) = (Vec::with_capacity(text.len() / CHUNK + 1), 0);
        for chunk in text.as_bytes().chunks(CHUNK) {
            before.push(total);
            total += memchr_iter(b'\n', chunk).count() as u64;
            meter.work.bytes_scanned += chunk.len() as u64;
            meter.charge(chunk.len())?;
        }
        total += u64::from(!text.is_empty() && !text.ends_with('\n'));
        Ok(Self {
            total: Some(total),
            before,
        })
    }

    /// The number of the line that starts at `at`, or its offset.
    fn place(&self, text: &str, at: usize) -> Place {
        let Some(before) = self.before.get(at / CHUNK) else {
            return Place::Byte(at as u64);
        };
        let part = text.as_bytes().get(at - at % CHUNK..at).unwrap_or_default();
        Place::Line(before + memchr_iter(b'\n', part).count() as u64 + 1)
    }
}

fn next(place: Place, at: usize) -> Place {
    match place {
        Place::Line(line) => Place::Line(line + 1),
        Place::Item(item) => Place::Item(item + 1),
        Place::Byte(_) => Place::Byte(at as u64),
    }
}

/// The next line break from `from`, before `to`, searched in charged pieces.
fn line_end(
    text: &str,
    mut from: usize,
    to: usize,
    meter: &mut Meter<'_>,
) -> Result<Option<usize>, Error> {
    let bytes = text.as_bytes().get(..to).unwrap_or_default();
    loop {
        let rest = bytes.get(from..).unwrap_or_default();
        let part = rest.get(..rest.len().min(CHUNK)).unwrap_or_default();
        if part.is_empty() {
            return Ok(None);
        }
        let found = memchr(b'\n', part);
        meter.charge(found.unwrap_or(part.len()) / 8 + 1)?;
        if let Some(found) = found {
            return Ok(Some(from + found));
        }
        from += part.len();
    }
}

/// Reads all lines if they fit the budget, else blocks of them and then every unusual one.
///
/// # Errors
///
/// Returns `Cancelled` when the caller stops the work.
pub(crate) fn read(
    text: &str,
    lines: &Lines,
    rows: &mut Rows,
    meter: &mut Meter<'_>,
) -> Result<Reading, Error> {
    let size = text.len();
    let cost = lines
        .total
        .map(|total| size as u64 + total.saturating_mul(ROW_COST));
    let before = meter.work.bytes_read;
    if cost.is_some_and(|cost| cost <= meter.limits.text_units) {
        let (mut at, mut place) = (0, Place::Line(1));
        while at < size {
            let end = line_end(text, at, size, meter)?.unwrap_or(size);
            rows.add(place, line(text, at, end), false, meter)?;
            at = end + 1;
            place = next(place, at);
        }
        return Ok(Reading {
            sampled: false,
            bytes: size as u64,
            searched: None,
        });
    }
    let mut novelty = Novelty::new();
    let gaps = sample(text, lines, rows, meter, &mut novelty)?;
    let all = lines.total == Some(meter.work.rows_read);
    let searched = if all {
        None
    } else {
        search(text, lines, rows, meter, &mut novelty, &gaps)?
    };
    Ok(Reading {
        sampled: !all,
        bytes: meter.work.bytes_read - before,
        searched,
    })
}

fn line(text: &str, from: usize, to: usize) -> &str {
    let line = text.get(from..to).unwrap_or_default();
    line.strip_suffix('\r').unwrap_or(line)
}

/// Reads blocks at the start, the end and evenly between; returns the ranges left out.
fn sample(
    text: &str,
    lines: &Lines,
    rows: &mut Rows,
    meter: &mut Meter<'_>,
    novelty: &mut Novelty,
) -> Result<Vec<(usize, usize)>, Error> {
    let size = text.len();
    let budget = usize::try_from(meter.limits.text_units).unwrap_or(usize::MAX);
    let (share, step) = ((budget / BLOCKS).max(1), (size / BLOCKS).max(1));
    let (mut used, mut done) = (0, Vec::new());
    for (turn, block) in spread(BLOCKS, BLOCKS).into_iter().enumerate() {
        let last = block + 1 == BLOCKS;
        let region = if last { size } else { (block + 1) * step };
        // The last block ends with the text; the others start evenly.
        let from = if last {
            size - share.min(step)
        } else {
            block * step
        };
        let first = if from == 0 {
            0
        } else {
            // From the byte before, so a line that starts right here counts.
            match line_end(text, from - 1, region, meter)? {
                Some(end) if end + 1 < size => end + 1,
                _ => continue,
            }
        };
        let (mut at, mut place, mut spent) = (first, lines.place(text, first), 0);
        while at < region && (last || spent < share && used < budget) {
            let end = line_end(text, at, size, meter)?.unwrap_or(size);
            let row = line(text, at, end);
            let cost = rows.cost(row, true) + usize::try_from(ROW_COST).unwrap_or_default();
            rows.add(place, row, true, meter)?;
            if let Some(known) = row.as_bytes().get(..row.len().min(CHUNK)) {
                novelty.learn(turn >= BLOCKS / 2, |detail| signature(detail, known));
            }
            spent += cost;
            used += cost;
            at = end + 1;
            place = next(place, at);
        }
        done.push((first, at.min(size)));
    }
    done.sort_unstable();
    let mut gaps = Vec::new();
    let mut from = 0;
    for (first, end) in done {
        if first > from {
            gaps.push((from, first));
        }
        from = from.max(end);
    }
    if from < size {
        gaps.push((from, size));
    }
    Ok(gaps)
}

/// Reads lines of unusual form from the gaps; returns the share checked in percent.
fn search(
    text: &str,
    lines: &Lines,
    rows: &mut Rows,
    meter: &mut Meter<'_>,
    novelty: &mut Novelty,
    gaps: &[(usize, usize)],
) -> Result<Option<u64>, Error> {
    let Some(detail) = novelty.choose() else {
        return Ok(None);
    };
    let total: usize = gaps.iter().map(|(from, to)| to - from).sum();
    let cost = total as u64
        + lines
            .total
            .unwrap_or(total as u64 / 64)
            .saturating_mul(CHECK_COST);
    let allowed = u128::from(meter.limits.search_units) * total as u128 / u128::from(cost.max(1));
    let allowed = usize::try_from(allowed).unwrap_or(usize::MAX);
    let bytes = text.as_bytes();
    let (mut checked, mut found, mut found_bytes) = (0, 0, 0);
    for (from, gap_end) in gaps {
        let to = from + part(gap_end - from, allowed, total);
        let mut at = *from;
        while at < to {
            let end = line_end(text, at, *gap_end, meter)?.unwrap_or(*gap_end);
            // Only the start of a huge line tells its form.
            let row = bytes.get(at..end.min(at + CHUNK)).unwrap_or_default();
            meter.work.bytes_scanned += row.len() as u64;
            meter.charge(row.len() + 8)?;
            if novelty.is_unusual(signature(detail, row)) {
                if found == meter.limits.found_rows || found_bytes >= meter.limits.found_bytes {
                    return Ok(None);
                }
                let row = line(text, at, end);
                found += 1;
                found_bytes += rows.cost(row, true) as u64;
                rows.add(lines.place(text, at), row, true, meter)?;
            }
            at = end + 1;
        }
        checked += to - from;
    }
    Ok(Some(
        (checked as u64 * 100)
            .checked_div(total as u64)
            .unwrap_or(100),
    ))
}
