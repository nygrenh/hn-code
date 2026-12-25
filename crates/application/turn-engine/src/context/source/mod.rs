//! What a summary is written from: the next request, what of it stays, and the rest as text.
use crate::prelude::*;

use std::num::NonZeroU32;

use agent::ChatMessage;
use session::{Anchor, KeptMessage, re_exports::TurnId};

use crate::{RequestSetup, SummaryOrder, SummaryReader};

use super::{
    ContextBudget, LoadedContext, byte_count,
    keep::{Keep, TokenRate, summary_tokens},
    render,
    root::{plan_text, summary_root_bytes},
    select::{Selection, rendered_bytes, select},
    usage,
};

/// The conversation a summary would replace, measured.
pub(crate) struct SummarySource {
    loaded: LoadedContext,
    selection: Selection,
    keep: Keep,
    rate: TokenRate,
    limit: u64,
    /// The input limit of the model that goes on from the summary, at most the writer's.
    reader_limit: u64,
    /// The last thing the summary covers.
    pub(crate) anchor: Anchor,
    /// The newest turn.
    pub(crate) leaf: TurnId,
    /// Estimated tokens of the next request.
    pub(crate) tokens: u64,
    /// Whether this model refused the conversation for its size.
    pub(crate) refused: bool,
}

impl SummarySource {
    /// Decides what a summary of `loaded` covers; `None` when nothing new is there.
    pub(crate) fn of(
        loaded: LoadedContext,
        setup: &RequestSetup,
        order: &SummaryOrder,
    ) -> Result<Option<Self>, Error> {
        let input = loaded.input(setup);
        let selection = select(&input)?;
        let usage = usage::measure(&input, &selection);
        let tokens = usage.used.tokens;
        let rate = TokenRate {
            tokens,
            bytes: selection.bytes(),
        };
        // A model that refused exactly this conversation takes less than that.
        let limited = |limit: u64, refused| match refused {
            true => limit.min(tokens),
            false => limit,
        };
        let limit = limited(usage.input_limit, order.refused);
        let refused = order.refused || usage::refused_bytes(input.view, input.model).is_some();
        let reader_limit = match order.reader {
            SummaryReader::Writer => limit,
            SummaryReader::Other {
                input_limit,
                refused,
            } => limit.min(limited(input_limit, refused)),
        };
        let keep = Keep::of(&selection, order.keep, reader_limit, rate);
        let Some(leaf) = loaded.view.turns.last().map(|leaf| leaf.turn.turn_id) else {
            return Ok(None);
        };
        if !keep.covers_work(&selection) {
            return Ok(None);
        }
        let Some(anchor) = anchor(&loaded, &selection, keep.covered) else {
            return Ok(None);
        };
        Ok(Some(Self {
            anchor,
            leaf,
            tokens,
            refused,
            limit,
            reader_limit,
            loaded,
            selection,
            keep,
            rate,
        }))
    }

    /// The conversation of the next request, up to the last reply and its results: a message
    /// that waits for an answer stays as it is.
    pub(crate) fn whole(&self) -> &[ChatMessage] {
        let steps = self.selection.steps.iter().rev();
        let answered = steps.skip_while(|step| step.work() == 0);
        self.up_to(answered.map(|step| step.end).next())
    }

    /// The same up to the anchor.
    pub(crate) fn covered(&self) -> &[ChatMessage] {
        let last = self.keep.covered.checked_sub(1);
        let end = last.and_then(|last| self.selection.steps.get(last));
        self.up_to(end.map(|step| step.end))
    }

    fn up_to(&self, end: Option<usize>) -> &[ChatMessage] {
        let messages = self.selection.messages.get(..end.unwrap_or_default());
        messages.unwrap_or_default()
    }

    /// Estimated tokens of a request with `messages`.
    pub(crate) fn tokens_with(&self, messages: &[ChatMessage]) -> u64 {
        let bytes = rendered_bytes(messages).saturating_add(self.selection.instructions);
        self.rate.tokens(bytes)
    }

    /// Estimated tokens of `bytes` of conversation.
    pub(crate) fn tokens_of(&self, bytes: usize) -> u64 {
        self.rate.tokens(byte_count(bytes))
    }

    /// Estimated tokens of the system prompt and the tools.
    pub(crate) fn instruction_tokens(&self) -> u64 {
        self.rate.tokens(self.selection.instructions)
    }

    /// Bytes of `tokens` of conversation.
    pub(crate) fn bytes_of(&self, tokens: u64) -> u64 {
        self.rate.bytes(tokens)
    }

    /// The budget with what the last reply reported.
    pub(crate) const fn budget(&self) -> &ContextBudget {
        &self.loaded.budget
    }

    /// The most tokens the writer can be sent.
    pub(crate) const fn limit(&self) -> u64 {
        self.limit
    }

    /// The tokens the summary may take.
    pub(crate) fn summary_tokens(&self) -> u64 {
        summary_tokens(self.reader_limit)
    }

    /// How many of the newest steps with a reply stay.
    pub(crate) const fn kept_steps(&self) -> usize {
        self.keep.replies
    }

    /// The covered user messages that stay.
    pub(crate) fn kept_messages(&self) -> &[KeptMessage] {
        &self.keep.messages
    }

    /// Whether a root with a summary of `bytes` is smaller than what it replaces. A plan counts
    /// on neither side, because the new root carries it on.
    pub(crate) fn frees_space(&self, bytes: usize) -> bool {
        let steps = self.selection.steps.iter().take(self.keep.covered);
        let covered: Vec<TurnId> = steps.map(|step| step.turn).collect();
        let turns = self.loaded.view.turns.iter().rev();
        let mut plans = turns
            .filter(|turn| covered.contains(&turn.turn.turn_id))
            .filter_map(|turn| turn.plan.as_ref());
        let root = self.selection.root.as_ref().map_or(0, |root| root.plan);
        let plan = plans.next().map_or(root, |plan| plan_text(plan).len());
        let replaced = rendered_bytes(self.covered()).saturating_sub(byte_count(plan));
        let kept = self.keep.messages.len();
        summary_root_bytes(bytes, kept).saturating_add(self.keep.message_bytes) < replaced
    }

    /// The covered range as plain text, oldest first, starting with the root's text.
    pub(crate) fn transcript(&self) -> String {
        let mut parts = Vec::new();
        let mut start = 0;
        for step in self.selection.steps.iter().take(self.keep.covered) {
            let messages = self.selection.messages.get(start..step.end);
            // A note of its own may stand before the step's messages.
            let users = (step.end - start) - step.count + step.messages.len();
            for message in messages.unwrap_or_default().iter().take(users) {
                if let ChatMessage::User { text } = message {
                    parts.push(format!("[User]\n{text}"));
                }
            }
            start = step.end;
            let turns = &self.loaded.view.turns;
            if let Some(turn) = turns.iter().find(|turn| turn.turn.turn_id == step.turn) {
                parts.push(render::reply_text(
                    turn,
                    step.round,
                    &self.loaded.blob_texts,
                ));
            }
        }
        parts.retain(|part| !part.is_empty());
        parts.join("\n\n")
    }
}

/// The place right before the first step that stays.
fn anchor(loaded: &LoadedContext, selection: &Selection, covered: usize) -> Option<Anchor> {
    let first = selection.steps.get(covered)?;
    let last = selection.steps.get(covered.checked_sub(1)?)?;
    if last.turn == first.turn {
        return Some(Anchor::Round {
            turn: first.turn,
            round: NonZeroU32::new(first.round.checked_sub(1)?)?,
        });
    }
    let turns = &loaded.view.turns;
    let index = turns
        .iter()
        .position(|turn| turn.turn.turn_id == first.turn)?;
    let before = turns.get(index.checked_sub(1)?)?;
    Some(Anchor::Turn(before.turn.turn_id))
}
