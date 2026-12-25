//! How much a reply may write, and whose limit a cut reply reached.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::{ChatRequest, OutputRoom};
use session::re_exports::{OutputLimit, Usage};

use super::{ASSUMED_BYTES_PER_TOKEN, ContextBudget, UsageSample};

/// Assumed bytes per token of text no reply has measured yet; low, so the estimate is high.
const DENSE_BYTES_PER_TOKEN: u64 = 2;
/// Tokens a chat template may add around one message.
const MESSAGE_TOKENS: u64 = 16;
/// The share of the window left free for estimate errors.
const MARGIN_SHARE: u64 = 32;
/// The smallest room worth naming; with less, the server decides.
const MIN_ROOM: u64 = 1024;
/// Servers stop a few tokens off a limit, at most this share of it.
const LIMIT_TOLERANCE_SHARE: u64 = 64;

impl ContextBudget {
    /// The output tokens `request` leaves free in the window.
    ///
    /// `None` when the window is unknown or nearly full. Without a usage sample the
    /// room is at least what the budget keeps free for the reply.
    pub fn output_room(&self, request: &ChatRequest) -> Option<OutputRoom> {
        let window = self.window_tokens()?;
        let bytes = u64::try_from(request.input_bytes()).unwrap_or(u64::MAX);
        let margin = window / MARGIN_SHARE;
        let free = |prompt: u64| window.saturating_sub(prompt).saturating_sub(margin);
        let room = match self.sample() {
            Some(UsageSample {
                context_bytes,
                input_tokens,
            }) => {
                let added = bytes.saturating_sub(context_bytes);
                free(input_tokens.saturating_add(added.div_ceil(DENSE_BYTES_PER_TOKEN)))
            }
            None => {
                let messages = u64::try_from(request.messages().len()).unwrap_or(u64::MAX);
                let prompt = bytes
                    .div_ceil(DENSE_BYTES_PER_TOKEN)
                    .saturating_add(messages.saturating_mul(MESSAGE_TOKENS));
                let input = self.input_limit();
                let kept = match bytes.div_ceil(ASSUMED_BYTES_PER_TOKEN) <= input {
                    true => window.saturating_sub(input),
                    false => 0,
                };
                free(prompt).max(kept)
            }
        };
        let room = Some(room).filter(|room| *room >= MIN_ROOM)?;
        OutputRoom::new(u32::try_from(room).unwrap_or(u32::MAX))
    }

    /// Tells whose limit a reply with `usage` reached; `room` is what its request offered.
    pub(crate) fn reached(&self, usage: Usage, room: Option<OutputRoom>) -> OutputLimit {
        if usage.output == 0 {
            return OutputLimit::Unknown;
        }
        let reached =
            |limit: u64, used: u64| used.saturating_add(limit / LIMIT_TOLERANCE_SHARE) >= limit;
        if let Some(tokens) = self.reply_limit()
            && reached(u64::from(tokens), usage.output)
        {
            return OutputLimit::Profile { tokens };
        }
        if let Some(tokens) = self.window_tokens() {
            let offered = room.filter(|_| self.reply_limit().is_none());
            let filled = offered.is_some_and(|room| reached(u64::from(room.get()), usage.output));
            if filled || reached(tokens, usage.input.saturating_add(usage.output)) {
                return OutputLimit::ContextWindow { tokens };
            }
        }
        OutputLimit::Provider
    }
}
