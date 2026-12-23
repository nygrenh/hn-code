//! Finished calls whose results the model has not seen, told to it with the id to recall them.
use crate::prelude::*;

use agent::{KEPT_PREFIX, KeptCall, SubCallOutcome, SubCallStatus};

use super::{Stop, data::body_size};
use crate::effects::CallKind;

/// Most calls the lines name.
const MAX_NAMED: usize = 3;
/// A result up to this size is not named when the script succeeded and printed something.
const SMALL_BYTES: u64 = 256;
/// Most texts held to see whether the script printed them.
const MAX_TEXTS: usize = 64;
/// Printed text up to this size reaches the model whole.
const SHOWN_BYTES: usize = agent::MAX_TOOL_PREVIEW_BYTES;

/// How much the model needs a result; ordered.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Worth {
    /// It can be read again.
    Read,
    /// A change that is already made.
    Change,
    /// Getting it again is slow or has effects.
    Costly,
}

/// One finished call with a result to recall.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Kept {
    call: KeptCall,
    worth: Worth,
    /// The text, if it is small enough to be shown whole.
    text: Option<String>,
}

impl Kept {
    /// Returns the call behind `outcome`, if a result of it can be recalled.
    pub(super) fn of(
        tool: &ToolDescriptor,
        kind: CallKind,
        subject: &str,
        outcome: &SubCallOutcome,
        text: Option<&str>,
    ) -> Option<Self> {
        let result = outcome.result()?;
        if !matches!(outcome.status(), SubCallStatus::Ok | SubCallStatus::Error) {
            return None;
        }
        let size = text.map_or(0, |text| text.len() as u64);
        let exit_code = match result.field("exit_code") {
            Some(agent::FieldValue::Int(code)) => i32::try_from(*code).ok(),
            _ => None,
        };
        Some(Self {
            call: KeptCall {
                call_id: outcome.call_id(),
                tool: tool.name().as_str().to_owned(),
                subject: subject.to_owned(),
                size: size.max(body_size(result)),
                exit_code,
            },
            worth: match (kind, tool.output()) {
                (CallKind::Read, _) => Worth::Read,
                (CallKind::Effect, agent::OutputKind::Diff) => Worth::Change,
                (CallKind::Effect, _) => Worth::Costly,
            },
            text: text
                .filter(|text| text.len() <= SHOWN_BYTES)
                .map(str::to_owned),
        })
    }
}

/// Every finished call, and the start of what was printed.
#[derive(Debug, Default)]
pub(super) struct KeptCalls {
    calls: Vec<Kept>,
    printed: String,
    /// Whether more was printed than the model is shown.
    overflowed: bool,
}

impl KeptCalls {
    pub(super) fn add(&mut self, mut kept: Kept) {
        if self.calls.len() >= MAX_TEXTS {
            kept.text = None;
        }
        self.calls.push(kept);
    }

    pub(super) fn printed(&mut self, text: &str) {
        self.overflowed |= self.printed.len() + text.len() > SHOWN_BYTES;
        if self.overflowed {
            self.printed.clear();
        } else {
            self.printed.push_str(text);
        }
    }

    /// Returns bounded lines naming the results the model may want, the largest first.
    pub(super) fn lines(self, stop: &Stop) -> Vec<String> {
        let done = *stop == Stop::Complete;
        let silent = self.printed.is_empty() && !self.overflowed;
        let mut worth: Vec<&Kept> = self
            .calls
            .iter()
            .filter(|kept| {
                let call = &kept.call;
                let shown = match &kept.text {
                    Some(text) => !self.overflowed && self.printed.contains(text.trim()),
                    None => false,
                };
                let small = call.size <= SMALL_BYTES && call.exit_code.unwrap_or(0) == 0;
                if done {
                    kept.worth == Worth::Costly && !shown && call.size > 0 && (silent || !small)
                } else {
                    kept.worth > Worth::Read || (call.size > SMALL_BYTES && !shown)
                }
            })
            .collect();
        worth.sort_by_key(|kept| std::cmp::Reverse((kept.worth, kept.call.size)));
        let mut lines: Vec<String> = worth
            .iter()
            .take(MAX_NAMED)
            .map(|kept| format!("{KEPT_PREFIX}{}]", kept.call))
            .collect();
        let more = worth.len().saturating_sub(MAX_NAMED);
        if more > 0 {
            lines.push(format!(
                "{KEPT_PREFIX}{more} more, which recent_calls() lists]"
            ));
        }
        lines
    }
}
