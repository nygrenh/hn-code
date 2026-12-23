//! Finished calls whose results the model has not seen, told to it with the id to recall them.
use crate::prelude::*;

use agent::{KEPT_PREFIX, KeptCall, SubCallOutcome, SubCallStatus};

use super::{
    Stop,
    data::body_size,
    forms::{MAX_FORMS, Unclear, is_misread},
};
use crate::{catalog::body_key, effects::CallKind, value::has_text};

/// Most calls the lines name.
const MAX_NAMED: usize = 3;
/// A result up to this size is not named when the script succeeded and printed something.
const SMALL_BYTES: u64 = 256;
/// A result below this size is as short as its form.
const MIN_FORM_BYTES: u64 = 64;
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
    /// The field that holds the text, if the tool gives one.
    field: Option<&'static str>,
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
            field: has_text(tool).then(|| body_key(tool)),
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
    pub(super) fn lines(&self, stop: &Stop) -> Vec<String> {
        let worth = self.worth(stop);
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

    /// Returns the named results whose form may explain how the script ended.
    ///
    /// A script that calls `shape` already asked for what it wants to know.
    pub(super) fn unclear(&self, stop: &Stop, source: &str) -> Vec<Unclear> {
        let printed = (!self.overflowed).then_some(self.printed.as_str());
        if !is_misread(stop, printed) || source.contains("shape(") {
            return Vec::new();
        }
        let worth = self.worth(stop);
        let named = worth.iter().take(MAX_NAMED).enumerate();
        named
            .filter(|(_, kept)| {
                kept.worth != Worth::Change
                    && kept.call.size >= MIN_FORM_BYTES
                    && !self.has_shown(kept)
            })
            .filter_map(|(line, kept)| {
                Some(Unclear {
                    line,
                    call_id: kept.call.call_id,
                    field: kept.field?,
                })
            })
            .take(MAX_FORMS)
            .collect()
    }

    /// Whether the script printed the whole result where the model sees it.
    fn has_shown(&self, kept: &Kept) -> bool {
        kept.text
            .as_ref()
            .is_some_and(|text| !self.overflowed && self.printed.contains(text.trim()))
    }

    /// The results the model may want, the most useful first.
    fn worth(&self, stop: &Stop) -> Vec<&Kept> {
        let done = *stop == Stop::Complete;
        let silent = self.printed.is_empty() && !self.overflowed;
        let mut worth: Vec<&Kept> = self
            .calls
            .iter()
            .filter(|kept| {
                let call = &kept.call;
                let shown = self.has_shown(kept);
                let small = call.size <= SMALL_BYTES && call.exit_code.unwrap_or(0) == 0;
                if done {
                    kept.worth == Worth::Costly && !shown && call.size > 0 && (silent || !small)
                } else {
                    kept.worth > Worth::Read || (call.size > SMALL_BYTES && !shown)
                }
            })
            .collect();
        worth.sort_by_key(|kept| std::cmp::Reverse((kept.worth, kept.call.size)));
        worth
    }
}
