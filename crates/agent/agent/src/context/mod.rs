use crate::prelude::*;

use crate::model::MAX_HISTORY_TURNS;

const MAX_CONTEXT_INPUT_BYTES: usize = 1024 * 1024;
const MAX_CONTEXT_TOOL_TEXT_BYTES: usize = 512 * 1024;

/// Explicit UTF-8 byte limits for one provider input context.
///
/// These limits count text bytes, not model tokens. History selection retains
/// only a contiguous suffix of complete adjacent user/assistant pairs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextBudget {
    max_input_bytes: usize,
    max_history_turns: usize,
    max_tool_text_bytes: usize,
}

impl ContextBudget {
    /// Creates a context budget with validated bounds.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `max_input_bytes` is zero or
    /// above 1 MiB, `max_history_turns` exceeds 40, or `max_tool_text_bytes`
    /// exceeds 512 KiB. A zero history or tool-text allowance is valid. No
    /// state is changed.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for any input.
    pub fn try_new(
        max_input_bytes: usize,
        max_history_turns: usize,
        max_tool_text_bytes: usize,
    ) -> Result<Self, Error> {
        if max_input_bytes == 0 || max_input_bytes > MAX_CONTEXT_INPUT_BYTES {
            return Err(agent_err!(
                InvalidRequest,
                "context input budget is invalid"
            ));
        }
        if max_history_turns > MAX_HISTORY_TURNS {
            return Err(agent_err!(
                InvalidRequest,
                "context history budget is invalid"
            ));
        }
        if max_tool_text_bytes > MAX_CONTEXT_TOOL_TEXT_BYTES {
            return Err(agent_err!(InvalidRequest, "context tool budget is invalid"));
        }
        Ok(Self {
            max_input_bytes,
            max_history_turns,
            max_tool_text_bytes,
        })
    }

    /// Maximum UTF-8 bytes across all counted and reserved input text.
    pub const fn max_input_bytes(self) -> usize {
        self.max_input_bytes
    }

    /// Maximum number of retained history turns.
    pub const fn max_history_turns(self) -> usize {
        self.max_history_turns
    }

    /// Maximum UTF-8 bytes of tool definitions and resolved tool activity.
    pub const fn max_tool_text_bytes(self) -> usize {
        self.max_tool_text_bytes
    }

    pub(crate) fn select_history(
        self,
        history: &[ChatTurn],
        current_message_bytes: usize,
        reserved_context_bytes: usize,
    ) -> Result<(Vec<ChatTurn>, usize), Error> {
        let base_bytes = current_message_bytes.saturating_add(reserved_context_bytes);
        if base_bytes > self.max_input_bytes {
            return Err(agent_err!(
                InvalidRequest,
                "current request exceeds context budget"
            ));
        }

        let mut selected = Vec::new();
        let mut selected_bytes = 0usize;
        let max_turns = self.max_history_turns.min(MAX_HISTORY_TURNS);
        let mut end = history.len();
        // Candidate pages may begin halfway through a turn. Align pairs from
        // the newest completed exchange rather than from the page boundary.
        while end > 0
            && history
                .get(end - 1)
                .is_some_and(|turn| turn.role() == ChatRole::User)
        {
            end -= 1;
        }
        while end >= 2 {
            let Some(assistant) = history.get(end - 1) else {
                break;
            };
            let Some(user) = history.get(end - 2) else {
                break;
            };
            if user.role() != ChatRole::User || assistant.role() != ChatRole::Assistant {
                break;
            }
            if selected.len() + 2 > max_turns {
                break;
            }
            let pair_bytes = user
                .content()
                .len()
                .saturating_add(assistant.content().len());
            if base_bytes
                .saturating_add(selected_bytes)
                .saturating_add(pair_bytes)
                > self.max_input_bytes
            {
                break;
            }
            selected.push(assistant.clone());
            selected.push(user.clone());
            selected_bytes = selected_bytes.saturating_add(pair_bytes);
            end -= 2;
        }
        selected.reverse();
        let omitted_turns = history.len().saturating_sub(selected.len());
        Ok((selected, omitted_turns))
    }
}

/// Measured UTF-8 byte counts for a [`ChatRequest`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ContextStats {
    /// Current message bytes, which bounded construction never truncates.
    pub current_message_bytes: usize,
    /// Retained history turn count.
    pub history_turns: usize,
    /// Retained history UTF-8 bytes.
    pub history_bytes: usize,
    /// Tool definition and activity UTF-8 bytes.
    pub tool_text_bytes: usize,
    /// Actual workspace context UTF-8 bytes, once attached.
    pub workspace_context_bytes: usize,
    /// Bytes reserved for workspace context supplied separately.
    pub reserved_context_bytes: usize,
    /// Total counted or reserved input bytes.
    pub total_input_bytes: usize,
    /// History turns omitted by bounded construction.
    pub omitted_history_turns: usize,
}

pub(crate) fn tool_definitions_bytes(tools: &[ToolDefinition]) -> usize {
    tools.iter().fold(0usize, |total, tool| {
        total
            .saturating_add(tool.name().len())
            .saturating_add(tool.description().len())
            .saturating_add(tool.parameters_schema().len())
    })
}

pub(crate) fn tool_activity_bytes(activities: &[ToolActivity]) -> usize {
    activities.iter().fold(0usize, |total, activity| {
        let calls = activity.calls().iter().fold(0usize, |subtotal, call| {
            subtotal
                .saturating_add(call.id().as_str().len())
                .saturating_add(call.name().len())
                .saturating_add(call.arguments().len())
        });
        let results = activity.results().iter().fold(0usize, |subtotal, result| {
            subtotal
                .saturating_add(result.call_id().as_str().len())
                .saturating_add(result.content().len())
        });
        total.saturating_add(calls).saturating_add(results)
    })
}
