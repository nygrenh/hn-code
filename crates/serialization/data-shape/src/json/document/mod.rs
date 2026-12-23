//! Describes a text that is one JSON document, sampling its records when it is large.
use crate::prelude::*;
use crate::{
    budget::CHUNK,
    json::{
        collect::Collect,
        records::records,
        scan::{End, scan},
    },
    output::{megabytes, percent},
    shapes::{ROOT, Shapes},
    signature::Novelty,
};

/// What was read of a document.
pub(crate) struct Document {
    pub(crate) shapes: Shapes,
    /// Set if not everything was read; one line that says what was.
    pub(crate) note: Option<String>,
}

/// Why a text is not one JSON document.
#[derive(Clone, Copy, Debug)]
pub(crate) enum NotJson {
    /// It stops being valid at this byte.
    Broken(usize),
    /// More follows after a whole value, as in JSON lines.
    More,
    /// It may be valid but nests deeper than is read.
    Deep,
}

/// `Err` says why the text is not described as one document.
///
/// # Errors
///
/// Returns `Cancelled` when the caller stops the work.
pub(crate) fn describe(
    text: &str,
    meter: &mut Meter<'_>,
) -> Result<Result<Document, NotJson>, Error> {
    let mut shapes = Shapes::new();
    let budget = usize::try_from(meter.limits.json_bytes).unwrap_or(usize::MAX);
    let limit = if text.len() <= budget {
        text.len()
    } else {
        budget / 2
    };
    let mut collect = Collect::new(&mut shapes, ROOT);
    match scan(text, 0, limit, meter, &mut collect)? {
        End::Done(end) => {
            meter.work.bytes_read += end as u64;
            let rest = text.get(end..).unwrap_or_default();
            // Only a little may follow; more values mean JSON lines.
            if rest.len() > CHUNK || !rest.trim_ascii().is_empty() {
                return Ok(Err(NotJson::More));
            }
            return Ok(Ok(Document { shapes, note: None }));
        }
        End::Bad(at) => {
            meter.work.bytes_read += at as u64;
            return Ok(Err(NotJson::Broken(at)));
        }
        End::Deep(at) => {
            meter.work.bytes_read += at as u64;
            return Ok(Err(NotJson::Deep));
        }
        End::Cut => meter.work.bytes_read += limit as u64,
    }
    collect.abandon_open();
    let found = records(text, &collect);
    let (mut read, mut places, mut searched) = (limit, 0, None);
    if let Some(records) = found {
        let mut novelty = Novelty::new();
        let gaps;
        (read, places, gaps) = records.sample(&mut shapes, limit, budget, meter, &mut novelty)?;
        searched = records.search(&mut shapes, &gaps, meter, &mut novelty)?;
    }
    meter.work.bytes_read += (read - limit) as u64;
    let (read, size) = (read as u64, text.len() as u64);
    let share = percent(read, size);
    let places = match places {
        0 => "only the start was read, not checked to its end".to_owned(),
        n => format!(
            "the start and records from {n} later places; fields after the records may be missing"
        ),
    };
    let rare = match searched {
        Some(100) => "all other records were checked for unusual form".to_owned(),
        Some(share) => format!("{share}% of the other records were checked for unusual form"),
        None => "rare values may be missing".to_owned(),
    };
    let note = format!(
        "sampled: {} of {} MB ({share}), {places}; {rare}; N+ means at least N\n",
        megabytes(read),
        megabytes(size),
    );
    Ok(Ok(Document {
        shapes,
        note: Some(note),
    }))
}
