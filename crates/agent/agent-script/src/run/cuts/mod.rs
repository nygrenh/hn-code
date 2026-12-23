//! Truncated results a script received, told to the model whether or not the script checked.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::BTreeMap;

use agent::{FieldValue, ScriptResult, SubCallOutcome, Truncation};

use super::data::MAX_INLINE_BODY;

/// Most groups the line names.
const MAX_GROUPS: usize = 4;
/// Most bytes of a reason the line shows.
const MAX_REASON_BYTES: usize = 40;

/// A tool and why its result was cut.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Cut {
    tool: String,
    reason: String,
}

impl Cut {
    /// Returns why the result of `tool` is incomplete, if it is; `body_cut` says its text was.
    pub(super) fn of(tool: &str, outcome: &SubCallOutcome, body_cut: bool) -> Option<Self> {
        let result = outcome.result()?;
        (body_cut || result.truncation() == Truncation::Truncated).then(|| Self {
            tool: tool.to_owned(),
            reason: reason(result, body_cut),
        })
    }
}

fn reason(result: &ScriptResult, body_cut: bool) -> String {
    let told = ["reason", "capture_loss"]
        .into_iter()
        .find_map(|name| match result.field(name) {
            Some(FieldValue::Text(text)) => Some(text),
            _ => None,
        });
    if let Some(text) = told {
        let end = text.floor_char_boundary(MAX_REASON_BYTES);
        let text = text.get(..end).unwrap_or_default();
        return text.replace(char::is_control, " ");
    }
    if body_cut {
        return format!("over {} MiB", MAX_INLINE_BODY >> 20);
    }
    // A read that stopped early says where to go on.
    if matches!(result.field("next_offset"), Some(FieldValue::Int(_))) {
        return "read_limit".to_owned();
    }
    "unknown limit".to_owned()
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
