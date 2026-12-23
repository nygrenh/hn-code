//! Sorts each line into the table, the JSON records or the patterns.
use crate::prelude::*;
use crate::{
    json,
    patterns::{LINE_BYTES, Patterns, Place},
    shapes::{ROOT, Shapes},
    table::Table,
};

/// Longer lines are only parsed as JSON when the whole text is read.
const SAMPLED_RECORD_BYTES: usize = 256 * 1024;

/// What the lines read so far hold.
pub(crate) struct Rows {
    pub(crate) table: Option<Table>,
    pub(crate) shapes: Shapes,
    pub(crate) records: u64,
    pub(crate) patterns: Patterns,
}

impl Rows {
    pub(crate) fn new(text: &str) -> Self {
        Self {
            table: Table::detect(text),
            ..Self::without_table()
        }
    }

    pub(crate) fn without_table() -> Self {
        Self {
            table: None,
            shapes: Shapes::new(),
            records: 0,
            patterns: Patterns::default(),
        }
    }

    pub(crate) fn held(&self) -> u64 {
        let table = self.table.as_ref().map_or(0, |t| t.shapes.len());
        self.patterns.held() + (self.shapes.len() + table) as u64
    }

    /// Bytes of a line that are looked at when it is read in detail.
    pub(crate) fn cost(&self, line: &str, sampled: bool) -> usize {
        let record = line.starts_with('{') && !(sampled && line.len() > SAMPLED_RECORD_BYTES);
        if record || self.table.is_some() {
            line.len()
        } else {
            line.len().min(LINE_BYTES)
        }
    }

    pub(crate) fn add(
        &mut self,
        place: Place,
        line: &str,
        sampled: bool,
        meter: &mut Meter<'_>,
    ) -> Result<(), Error> {
        let cost = self.cost(line, sampled);
        meter.work.rows_read += 1;
        meter.work.bytes_read += cost as u64;
        meter.charge(cost + 1)?;
        if let Some(table) = &mut self.table {
            if place == Place::Line(1) || table.add(line, &mut Vec::new()) {
                return Ok(());
            }
        } else if line.starts_with('{')
            && cost == line.len()
            && json::add_record(&mut self.shapes, ROOT, line, meter)?
        {
            self.records += 1;
            return Ok(());
        }
        self.patterns.add(place, line);
        Ok(())
    }
}
