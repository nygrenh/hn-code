//! Describes text: one JSON document, a table, or lines of records and patterns.
use crate::prelude::*;
use crate::{
    budget::CHUNK,
    json::{self, NotJson},
    output::{Style, megabytes, percent},
    patterns::LINE_BYTES,
    shapes::ROOT,
    text::{
        lines::Rows,
        plan::{Lines, Reading},
    },
};

mod lines;
mod plan;

/// Describes `text` in at most `limit` bytes; returns whether it was sampled.
///
/// # Errors
///
/// Returns `Cancelled` when the caller stops the work.
pub(crate) fn describe(
    text: &str,
    mode: Mode,
    limit: usize,
    meter: &mut Meter<'_>,
) -> Result<(String, bool), Error> {
    let size = text.len();
    let Some(start) = first_text(text, meter)? else {
        return Ok((format!("empty text, {size} bytes\n"), false));
    };
    let mut broken = None;
    if text
        .get(start..)
        .is_some_and(|rest| rest.starts_with(['{', '[']))
    {
        match json::describe_document(text.get(start..).unwrap_or_default(), meter)? {
            Ok(document) => return Ok(document_text(document, size, mode, limit, meter)),
            Err(reason) => {
                broken = match reason {
                    NotJson::Broken(at) => Some(format!("is not valid at byte {}", start + at)),
                    NotJson::Deep => Some("nests too deeply to be read".to_owned()),
                    NotJson::More => None,
                };
            }
        }
    }
    let lines = Lines::count(text, meter)?;
    let mut rows = Rows::new(text);
    let reading = plan::read(text, &lines, &mut rows, meter)?;
    meter.work.entries_held += rows.held();
    let sampled = reading.sampled || rows.patterns.long > 0;
    Ok((
        lines_text(rows, &reading, &lines, size, broken, mode, limit),
        sampled,
    ))
}

/// Where the first byte that is not whitespace is.
fn first_text(text: &str, meter: &mut Meter<'_>) -> Result<Option<usize>, Error> {
    for (at, chunk) in text.as_bytes().chunks(CHUNK).enumerate() {
        // No early exit inside the check, so that it can use wide registers.
        if !chunk.iter().fold(true, |blank, b| {
            blank & matches!(b, b' ' | b'\t' | b'\r' | b'\n')
        }) {
            return Ok(chunk
                .iter()
                .position(|b| !b.is_ascii_whitespace())
                .map(|p| at * CHUNK + p));
        }
        meter.work.bytes_scanned += chunk.len() as u64;
        meter.charge(chunk.len())?;
    }
    Ok(None)
}

fn document_text(
    mut document: json::Document,
    size: usize,
    mode: Mode,
    limit: usize,
    meter: &mut Meter<'_>,
) -> (String, bool) {
    let sampled = document.note.is_some();
    let mut out = format!(
        "JSON text, {size} bytes\n{}",
        document.note.unwrap_or_default()
    );
    document.shapes.find_maps(mode);
    meter.work.entries_held += document.shapes.len() as u64;
    let style = Style {
        mode,
        sampled,
        null: "None",
        dict: "dict",
    };
    out.push_str(
        &document
            .shapes
            .render("value", style, limit.saturating_sub(out.len())),
    );
    (out, sampled)
}

/// The header, what was read, then records and the lines that are none.
fn lines_text(
    mut rows: Rows,
    reading: &Reading,
    lines: &Lines,
    size: usize,
    broken: Option<String>,
    mode: Mode,
    limit: usize,
) -> String {
    let mut style = Style {
        mode,
        sampled: reading.sampled,
        null: "None",
        dict: "dict",
    };
    let total = lines
        .total
        .map_or("uncounted".to_owned(), |total| total.to_string());
    let more = if reading.sampled { "+" } else { "" };
    let legend = if mode == Mode::Full {
        "# is a number, * is text"
    } else {
        "# is a number, * is hidden text"
    };
    let mut out = if let Some(table) = &mut rows.table {
        let title = table.title(mode);
        format!(
            "{title}: {}{more} of {total} lines, {size} bytes\n",
            table.rows + 1
        )
    } else if rows.records > 0 {
        format!(
            "JSON lines: {}{more} of {total} lines, {size} bytes\n",
            rows.records
        )
    } else {
        format!("text, {total} lines, {size} bytes; {legend}\n")
    };
    out.push_str(&reading_note(reading, size));
    // A JSON-like start that breaks at once is just text, or JSON lines.
    if let Some(reason) = broken.filter(|_| rows.records == 0) {
        out.push_str(&format!("starts like JSON but {reason}\n"));
    }
    let left = rows.patterns.lines;
    let shapes = match &mut rows.table {
        Some(table) => {
            style = Style {
                null: "empty",
                dict: "text cells",
                ..style
            };
            Some(("row", &mut table.shapes))
        }
        None if rows.records > 0 => Some(("record", &mut rows.shapes)),
        None => None,
    };
    if let Some((label, shapes)) = shapes {
        shapes.find_maps(mode);
        let room = limit.saturating_sub(out.len());
        let room = if left > 0 { room * 2 / 3 } else { room };
        out.push_str(&shapes.render(label, style, room));
        if left == 0 {
            return out;
        }
        let kind = if label == "row" {
            "outside the table"
        } else {
            "not JSON"
        };
        out.push_str(&format!("{kind}: {left}{more} lines; {legend}\n"));
    }
    out.push_str(&rows.patterns.render(style, limit.saturating_sub(out.len())));
    out
}

fn reading_note(reading: &Reading, size: usize) -> String {
    if !reading.sampled {
        return String::new();
    }
    let share = percent(reading.bytes, size as u64);
    let rare = match reading.searched {
        Some(100) => "all other lines were checked for unusual form, but rare words may be missing"
            .to_owned(),
        Some(share) => format!(
            "{share}% of the other lines were checked for unusual form; rare values may be missing"
        ),
        None => "rare values may be missing".to_owned(),
    };
    format!(
        "sampled: {} of {} MB ({share}); {rare}; N+ means at least N\n",
        megabytes(reading.bytes),
        megabytes(size as u64),
    )
}

/// Adds texts from a list as if each were a line.
pub(crate) struct TextItems(Rows);

impl TextItems {
    pub(crate) fn new() -> Self {
        Self(Rows::without_table())
    }

    pub(crate) fn add(
        &mut self,
        at: usize,
        text: &str,
        meter: &mut Meter<'_>,
    ) -> Result<(), Error> {
        let (text, _) = crate::form::clip(text, LINE_BYTES + 1);
        self.0
            .add(crate::patterns::Place::Item(at as u64), text, false, meter)
    }

    pub(crate) fn render(mut self, style: Style, limit: usize, meter: &mut Meter<'_>) -> String {
        meter.work.entries_held += self.0.held();
        let mut out = String::new();
        if self.0.records > 0 {
            self.0.shapes.find_maps(style.mode);
            let some = if self.0.patterns.lines > 0 {
                limit * 2 / 3
            } else {
                limit
            };
            out = self.0.shapes.render("items that are JSON", style, some);
        }
        if self.0.patterns.lines > 0 {
            out.push_str(
                &self
                    .0
                    .patterns
                    .render(style, limit.saturating_sub(out.len())),
            );
        }
        debug_assert!(self.0.shapes.get(ROOT).is_some());
        out
    }
}
