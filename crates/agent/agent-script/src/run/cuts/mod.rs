//! Truncated results a script received, told to the model whether or not the script checked.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::BTreeMap;

use agent::SubCallOutcome;

use crate::value::{self, Body};

/// Most groups the line names.
const MAX_GROUPS: usize = 4;

/// A tool and why its result was cut.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Cut {
    tool: String,
    reason: String,
}

impl Cut {
    /// Returns why the result of `tool` is incomplete, if it is.
    pub(super) fn of(tool: &str, outcome: &SubCallOutcome, body: &Body) -> Option<Self> {
        let result = Some(outcome.result()?);
        let reason = value::reason(result, body)?;
        value::is_truncated(result, body).then(|| Self {
            tool: tool.to_owned(),
            reason: reason.to_owned(),
        })
    }
}

/// How many results were cut, by tool and reason.
#[derive(Debug, Default)]
pub(crate) struct Cuts(BTreeMap<Cut, u32>);

impl Cuts {
    pub(super) fn add(&mut self, cut: Cut) {
        *self.0.entry(cut).or_default() += 1;
    }

    /// Returns one bounded line, or `None` when every result was whole.
    pub(crate) fn line(&self) -> Option<String> {
        if self.0.is_empty() {
            return None;
        }
        let mut groups = self
            .0
            .iter()
            .take(MAX_GROUPS)
            .map(|(Cut { tool, reason }, count)| match count {
                1 => format!("{tool} ({reason})"),
                count => format!("{count}x {tool} ({reason})"),
            })
            .collect::<Vec<_>>();
        let more: u32 = self.0.values().skip(MAX_GROUPS).sum();
        if more > 0 {
            groups.push(format!("{more} more"));
        }
        Some(format!(
            "truncated results, data is missing: {}",
            groups.join(", ")
        ))
    }
}

#[cfg(test)]
mod tests;
