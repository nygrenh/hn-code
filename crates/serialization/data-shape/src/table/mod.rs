//! Text tables with a header line, such as CSV and TSV.
use crate::prelude::*;
use crate::{
    json::add_number,
    output::quote,
    shapes::{Id, ROOT, Shapes},
};

const MAX_COLUMNS: usize = 60;
/// Rows after the header that must agree before a text is taken for a table.
const PROBE_ROWS: usize = 20;
/// Bytes looked at for that.
const PROBE_BYTES: usize = 64 * 1024;
/// Rows before structure mode may believe the header.
const TRUSTED_ROWS: u64 = 20;

/// A detected table and the merged shape of its rows.
pub(crate) struct Table {
    delimiter: u8,
    header: Vec<String>,
    columns: Vec<Id>,
    pub(crate) shapes: Shapes,
    pub(crate) rows: u64,
}

impl Table {
    /// Detects a table by its first lines: a header of names over columns that hold numbers.
    pub(crate) fn detect(text: &str) -> Option<Self> {
        let probe = text.get(..text.floor_char_boundary(PROBE_BYTES))?;
        let mut lines = probe.lines();
        let first = lines.next()?;
        let mut rows: Vec<&str> = lines
            .filter(|line| !line.is_empty())
            .take(PROBE_ROWS + 1)
            .collect();
        if rows.len() > PROBE_ROWS || probe.len() < text.len() {
            rows.pop();
        }
        if rows.len() < 2 {
            return None;
        }
        let delimiter = *b",\t;"
            .iter()
            .max_by_key(|d| first.bytes().filter(|b| b == *d).count())?;
        let mut header = Vec::new();
        if !cells(first, delimiter, |cell| header.push(cell.trim().to_owned())) {
            return None;
        }
        if !(2..=MAX_COLUMNS).contains(&header.len()) || !is_header(&header) {
            return None;
        }
        let (mut numeric, mut same) = (vec![0; header.len()], 0);
        for row in &rows {
            let mut at = 0;
            let whole = cells(row, delimiter, |cell| {
                if let Some(count) = numeric.get_mut(at) {
                    *count += usize::from(is_numeric(cell));
                }
                at += 1;
            });
            same += usize::from(whole && at == header.len());
        }
        // One odd row among many is worth reporting, not a reason to give up.
        if same * 10 < rows.len() * 9 || !numeric.iter().any(|count| count * 10 >= rows.len() * 9) {
            return None;
        }
        let mut shapes = Shapes::new();
        let (mut hint, serial) = (0, shapes.next_serial());
        let columns = header
            .iter()
            .map(|name| shapes.field(ROOT, name, &mut hint, serial))
            .collect();
        shapes.abandon(ROOT, serial);
        Some(Self {
            delimiter,
            header,
            columns,
            shapes,
            rows: 0,
        })
    }

    /// Adds a row if it has as many cells as the header; `ranges` is reused between rows.
    pub(crate) fn add<'r>(&mut self, row: &'r str, found: &mut Vec<&'r str>) -> bool {
        found.clear();
        let whole = cells(row, self.delimiter, |cell| {
            if found.len() <= MAX_COLUMNS {
                found.push(cell);
            }
        });
        if !whole || found.len() != self.columns.len() {
            return false;
        }
        self.rows += 1;
        self.shapes.dict(ROOT, found.len(), false);
        for (cell, column) in found.iter().zip(&self.columns) {
            if cell.is_empty() {
                self.shapes.null(*column);
            } else if is_plain_number(cell) {
                add_number(&mut self.shapes, *column, cell);
            } else {
                self.shapes.text(*column, cell);
            }
        }
        true
    }

    /// `CSV with 4 columns named in line 1`; hides names that may be data in structure mode.
    pub(crate) fn title(&mut self, mode: Mode) -> String {
        let kind = match self.delimiter {
            b',' => "CSV".to_owned(),
            b'\t' => "tab-separated table".to_owned(),
            other => format!(
                "table separated by {}",
                quote(&char::from(other).to_string())
            ),
        };
        let trusted = mode == Mode::Full || self.rows >= TRUSTED_ROWS && self.has_number_column();
        if !trusted {
            self.shapes.number_fields(ROOT);
        }
        let names = if trusted { " named in line 1" } else { "" };
        format!("{kind} with {} columns{names}", self.header.len())
    }

    /// Whether some column holds numbers in nearly all rows, so that its name is no value.
    fn has_number_column(&self) -> bool {
        self.columns
            .iter()
            .filter_map(|id| self.shapes.get(*id))
            .any(|shape| {
                (shape.ints + shape.floats).saturating_mul(10) >= self.rows.saturating_mul(9)
            })
    }
}

/// Splits a row, honouring double quotes; false if a quote never closes.
fn cells<'r>(row: &'r str, delimiter: u8, mut each: impl FnMut(&'r str)) -> bool {
    let bytes = row.as_bytes();
    let mut from = 0;
    loop {
        let rest = bytes.get(from..).unwrap_or_default();
        let (content, end) = if rest.first() == Some(&b'"') {
            let mut at = from + 1;
            loop {
                let Some(quote) = memchr::memchr(b'"', bytes.get(at..).unwrap_or_default()) else {
                    return false;
                };
                at += quote + 1;
                if bytes.get(at) != Some(&b'"') {
                    break;
                }
                at += 1;
            }
            (from + 1..at - 1, at)
        } else {
            let len = memchr::memchr(delimiter, rest).unwrap_or(rest.len());
            (from..from + len, from + len)
        };
        each(row.get(content).unwrap_or_default());
        match bytes.get(end) {
            None => return true,
            Some(b) if *b == delimiter => from = end + 1,
            Some(_) => return false,
        }
    }
}

fn is_header(names: &[String]) -> bool {
    let named = |name: &String| {
        name.len() <= 60
            && name.starts_with(|c: char| c.is_alphabetic() || c == '_')
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || "_- ./()%#".contains(c))
    };
    let mut sorted: Vec<&String> = names.iter().collect();
    sorted.sort_unstable();
    sorted.dedup();
    sorted.len() == names.len() && names.iter().all(named)
}

/// Digits with punctuation: a number, date, time or amount.
fn is_numeric(cell: &str) -> bool {
    cell.bytes().any(|b| b.is_ascii_digit())
        && cell
            .bytes()
            .all(|b| b.is_ascii_digit() || b"-+.,:/ TZ%".contains(&b))
}

/// A number without padding, so that codes such as `007` stay text.
fn is_plain_number(cell: &str) -> bool {
    let digits = cell.strip_prefix('-').unwrap_or(cell);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, "0"));
    let all = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    all(whole) && all(fraction) && (whole.len() == 1 || !whole.starts_with('0'))
}
