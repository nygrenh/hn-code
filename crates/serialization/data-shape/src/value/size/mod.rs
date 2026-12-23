//! Counts nested values before anything is read.
use crate::prelude::*;
use crate::{budget::ROW_COST, patterns::LINE_BYTES, shapes::MAX_DEPTH, value::walk::VALUE_COST};

/// How large a value is, counted up to a limit.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Size {
    pub(crate) values: u64,
    /// What reading every text would cost.
    pub(crate) text_cost: u64,
    /// Everything was counted.
    pub(crate) complete: bool,
}

impl Size {
    /// Counts nested values without looking at them.
    ///
    /// # Errors
    ///
    /// Returns `Cancelled` when the caller stops the work.
    pub(crate) fn of<'v, V: ValueRef<'v>>(value: V, meter: &mut Meter<'_>) -> Result<Self, Error> {
        let mut size = Self {
            complete: true,
            ..Self::default()
        };
        let mut stack = Vec::new();
        let mut next = Some(value);
        loop {
            if let Some(value) = next.take() {
                size.values += 1;
                meter.work.values_visited += 1;
                meter.charge(VALUE_COST)?;
                if size.values >= meter.limits.count_values {
                    size.complete = false;
                    return Ok(size);
                }
                match value.node() {
                    Node::Str(text) => {
                        let read = text.len().min(LINE_BYTES) as u64;
                        size.text_cost += read + ROW_COST;
                    }
                    Node::List(len) if stack.len() < MAX_DEPTH => {
                        stack.push((value, false, len, 0))
                    }
                    Node::Dict(len) if stack.len() < MAX_DEPTH => stack.push((value, true, len, 0)),
                    _ => size.text_cost += crate::budget::ROW_COST,
                }
            }
            let Some((value, dict, len, at)) = stack.last_mut() else {
                return Ok(size);
            };
            if at == len {
                stack.pop();
                continue;
            }
            next = if *dict {
                value.entry(*at).map(|e| e.1)
            } else {
                value.item(*at)
            };
            *at += 1;
        }
    }
}
