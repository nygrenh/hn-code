//! Estimates how much a request would hold after a summary.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use crate::context::{byte_count, select::Selection};

/// The share of the input limit that kept steps, and kept messages, may each take.
const KEPT_SHARE: u64 = 8;
/// Most user messages a summary keeps.
const MAX_KEPT_MESSAGES: usize = 128;
/// The share of the input limit a summary may take, and its bounds in tokens.
const SUMMARY_SHARE: u64 = 16;
const MIN_SUMMARY_TOKENS: u64 = 768;
const MAX_SUMMARY_TOKENS: u64 = 8 * 1024;

/// The tokens left after a summary: fixed prompt, notes, plan, summary text, the newest steps and the
/// user's newest messages. The latest step and message always stay.
pub(super) fn after_summary(selection: &Selection, limit: u64, tokens: impl Fn(u64) -> u64) -> u64 {
    let root = selection.root.as_ref();
    let plan = root.map_or(0, |root| tokens(byte_count(root.plan)));
    let summary = (limit / SUMMARY_SHARE).clamp(MIN_SUMMARY_TOKENS, MAX_SUMMARY_TOKENS);
    let fixed = tokens(selection.instructions.saturating_add(selection.notes))
        .saturating_add(plan)
        .saturating_add(summary);

    let steps = selection.steps.iter().rev();
    let steps = steps.map(|step| step.total.saturating_sub(step.user));
    let kept = root.into_iter().flat_map(|root| root.kept.iter().rev());
    let messages = selection.steps.iter().rev().map(|step| step.user);
    let messages = messages.chain(kept.map(|bytes| byte_count(*bytes)));
    let mut steps = steps.filter(|bytes| *bytes > 0).map(&tokens);
    let mut messages = messages.filter(|bytes| *bytes > 0).map(&tokens);

    let (step, message) = (
        steps.next().unwrap_or_default(),
        messages.next().unwrap_or_default(),
    );
    let always = fixed.saturating_add(step).saturating_add(message);
    let share = limit / KEPT_SHARE;
    let mut spare = (limit / 2).saturating_sub(always);
    let more_steps = fill(steps, share.saturating_sub(step).min(spare));
    spare = spare.saturating_sub(more_steps);
    let more_messages = fill(
        messages.take(MAX_KEPT_MESSAGES.saturating_sub(1)),
        share.saturating_sub(message).min(spare),
    );
    always
        .saturating_add(more_steps)
        .saturating_add(more_messages)
}

/// Adds up whole sizes until the next one would pass `room`.
fn fill(sizes: impl Iterator<Item = u64>, room: u64) -> u64 {
    let mut used = 0_u64;
    for size in sizes {
        let next = used.saturating_add(size);
        if next > room {
            break;
        }
        used = next;
    }
    used
}
