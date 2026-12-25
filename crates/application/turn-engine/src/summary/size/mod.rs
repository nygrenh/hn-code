//! How a summary is written: what goes into one request, and how many parts there are else.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::{ChatMessage, MAX_CHAT_REQUEST_BYTES};
use session::SummaryMethod;

use crate::ASSUMED_BYTES_PER_TOKEN;

use super::{
    SummaryDraft,
    instruction::{Instruction, Unusable},
    write::part_text,
};

/// Most parts a conversation is read in.
pub(super) const MAX_PARTS: u16 = 16;

/// What the writer is about to send, estimated before anything is sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SummaryForecast {
    /// How it reads the conversation at first.
    pub method: SummaryMethod,
    /// The requests this takes when every answer is usable.
    pub requests: u16,
    /// The tokens they send together.
    pub input_tokens: u64,
    /// The most tokens their answers may take together.
    pub output_tokens: u64,
}

impl SummaryDraft {
    /// Estimates the run of [`Self::write`]; `None` when the conversation is too long for the
    /// model, even in parts.
    pub fn forecast(&self) -> Option<SummaryForecast> {
        let source = &self.source;
        let answer = self.answer_tokens();
        if let Some((method, messages)) = self.in_one_request().next() {
            let instruction = assumed_tokens(&self.instruction(method, None));
            return Some(SummaryForecast {
                method,
                requests: 1,
                input_tokens: source.tokens_with(messages).saturating_add(instruction),
                output_tokens: answer,
            });
        }
        let method = SummaryMethod::Transcript;
        let transcript = source.transcript();
        let requests = self.parts(transcript.len())?;
        let every = source
            .instruction_tokens()
            .saturating_add(assumed_tokens(&self.instruction(method, None)))
            .saturating_add(assumed_tokens(&part_text(MAX_PARTS, false, "", "")));
        let before = source.summary_tokens();
        Some(SummaryForecast {
            method,
            requests,
            input_tokens: source
                .tokens_of(transcript.len())
                .saturating_add(every.saturating_mul(u64::from(requests)))
                .saturating_add(before.saturating_mul(u64::from(requests) - 1)),
            output_tokens: answer.saturating_mul(u64::from(requests)),
        })
    }

    /// The ways to read the conversation in one request that fit the window, best first.
    pub(super) fn in_one_request(&self) -> impl Iterator<Item = (SummaryMethod, &[ChatMessage])> {
        let source = &self.source;
        let whole = (!source.refused).then(|| (SummaryMethod::Whole, source.whole()));
        whole
            .into_iter()
            .chain([(SummaryMethod::ToAnchor, source.covered())])
            .filter(|_| !source.trimmed)
            .filter(|(method, messages)| self.fits(*method, messages))
    }

    /// How many parts `transcript` bytes are read in; `None` when they are too many.
    pub(super) fn parts(&self, transcript: usize) -> Option<u16> {
        let source = &self.source;
        let first = self.part_bytes(0);
        let later = self.part_bytes(
            usize::try_from(source.bytes_of(source.summary_tokens())).unwrap_or(usize::MAX),
        );
        let more = transcript.saturating_sub(first).div_ceil(later.max(1));
        let parts = u16::try_from(more).ok()?.checked_add(1)?;
        (first > 0 && later > 0 && parts <= MAX_PARTS).then_some(parts)
    }

    /// Whether `messages`, the request for a summary and its answer go into the window.
    fn fits(&self, method: SummaryMethod, messages: &[ChatMessage]) -> bool {
        let source = &self.source;
        let instruction = self.instruction(method, None);
        let tokens = source
            .tokens_with(messages)
            .saturating_add(assumed_tokens(&instruction))
            .saturating_add(self.answer_tokens());
        tokens <= self.window()
    }

    /// The model's window, or the input limit when it is unknown.
    fn window(&self) -> u64 {
        let budget = self.source.budget();
        budget.window_tokens().unwrap_or(budget.input_limit())
    }

    /// Room for the answer: the profile's limit, or twice the summary to allow for reasoning.
    pub(super) fn answer_tokens(&self) -> u64 {
        let source = &self.source;
        let limit = source.budget().reply_limit().map(u64::from);
        limit.unwrap_or(source.summary_tokens().saturating_mul(2))
    }

    pub(super) fn instruction(&self, method: SummaryMethod, unusable: Option<Unusable>) -> String {
        let source = &self.source;
        Instruction {
            method,
            kept_steps: source.kept_steps(),
            max_tokens: source.summary_tokens(),
            focus: self.focus.as_ref(),
            unusable,
        }
        .text()
    }

    /// Bytes of text one part may hold beside a summary so far of `summary` bytes: at most half
    /// the input limit, and what the window leaves.
    pub(super) fn part_bytes(&self, summary: usize) -> usize {
        let source = &self.source;
        let instruction = self.instruction(SummaryMethod::Transcript, Some(Unusable::NoHeadings));
        let frame = part_text(MAX_PARTS, true, "", "");
        let free = self
            .window()
            .saturating_sub(source.instruction_tokens())
            .saturating_sub(assumed_tokens(&instruction))
            .saturating_sub(assumed_tokens(&frame))
            .saturating_sub(self.answer_tokens());
        let bytes = source.bytes_of(free.min(source.limit() / 2));
        let bytes = usize::try_from(bytes).unwrap_or(usize::MAX);
        bytes
            .min(MAX_CHAT_REQUEST_BYTES / 2)
            .saturating_sub(summary)
    }
}

fn assumed_tokens(text: &str) -> u64 {
    let bytes = u64::try_from(text.len()).unwrap_or(u64::MAX);
    bytes.div_ceil(ASSUMED_BYTES_PER_TOKEN)
}
