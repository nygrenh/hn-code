//! Merges streamed `reasoning_details` pieces into the array replayed next round.
use crate::prelude::*;

use agent::{MAX_REPLAY_STATE_BYTES, ReplayFormat, ReplayState};
use json_base::serde_json::{self, Value};
use observe_base::tracing::warn;

// Streamed pieces of these fields concatenate; every other field keeps its first non-null value.
const CONCATENATED: [&str; 3] = ["text", "summary", "data"];
// Allowance per entry for keys and punctuation in the size estimate.
const ENTRY_OVERHEAD_BYTES: usize = 256;

/// Accumulates one round's reasoning details.
///
/// A piece merges into an earlier entry with the same `index` and `type`
/// (or, without an index, into the last index-less entry of its type);
/// otherwise it starts a new entry. Entry order is arrival order.
#[derive(Debug, Default)]
pub(crate) struct DetailsMerger {
    entries: Vec<Value>,
    estimated_bytes: usize,
    overflowed: bool,
}

impl DetailsMerger {
    /// Adds one piece and returns its reasoning text, if any.
    pub(crate) fn push(&mut self, piece: Value) -> Result<Option<String>, Error> {
        let Value::Object(fields) = piece else {
            return Err(agent_openrouter_err!(
                InvalidResponse,
                "provider reasoning detail is not an object"
            ));
        };
        let text = match fields.get("type").and_then(Value::as_str) {
            Some("reasoning.text") => fields.get("text"),
            Some("reasoning.summary") => fields.get("summary"),
            _ => None,
        }
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
        if self.overflowed {
            return Ok(text);
        }
        let added = CONCATENATED
            .iter()
            .filter_map(|key| fields.get(*key).and_then(Value::as_str))
            .map(str::len)
            .fold(ENTRY_OVERHEAD_BYTES, usize::saturating_add);
        self.estimated_bytes = self.estimated_bytes.saturating_add(added);
        if self.estimated_bytes > MAX_REPLAY_STATE_BYTES {
            self.overflow(self.estimated_bytes);
            return Ok(text);
        }
        let index = fields.get("index").and_then(Value::as_u64);
        let kind = fields
            .get("type")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let target = self.target(index, kind.as_deref());
        match target.and_then(|position| self.entries.get_mut(position)) {
            Some(Value::Object(entry)) => {
                for (key, value) in fields {
                    match (entry.get_mut(&key), value) {
                        (Some(Value::String(existing)), Value::String(more))
                            if CONCATENATED.contains(&key.as_str()) =>
                        {
                            existing.push_str(&more);
                        }
                        (Some(existing), value) if existing.is_null() => *existing = value,
                        (Some(_), _) => {}
                        (None, value) => {
                            entry.insert(key, value);
                        }
                    }
                }
            }
            _ => self.entries.push(Value::Object(fields)),
        }
        Ok(text)
    }

    fn target(&self, index: Option<u64>, kind: Option<&str>) -> Option<usize> {
        let same = |entry: &Value| {
            entry.get("index").and_then(Value::as_u64) == index
                && entry.get("type").and_then(Value::as_str) == kind
        };
        match index {
            Some(_) => self.entries.iter().rposition(same),
            None => self
                .entries
                .len()
                .checked_sub(1)
                .filter(|last| self.entries.get(*last).is_some_and(same)),
        }
    }

    fn overflow(&mut self, bytes: usize) {
        warn!(
            json_bytes = bytes,
            "dropping reasoning replay state over the size bound"
        );
        self.overflowed = true;
        self.entries = Vec::new();
    }

    /// Returns the merged array as replay state; `None` when empty or over the bound.
    pub(crate) fn finish(&mut self) -> Option<ReplayState> {
        if self.overflowed || self.entries.is_empty() {
            return None;
        }
        let array = Value::Array(std::mem::take(&mut self.entries));
        let json = serde_json::to_vec(&array)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())?;
        let bytes = json.len();
        match ReplayState::try_new(ReplayFormat::OpenRouterReasoningDetailsV1, json) {
            Ok(state) => Some(state),
            Err(_) => {
                self.overflow(bytes);
                None
            }
        }
    }
}
