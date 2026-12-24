//! What a summary of a request leaves word for word. The estimate of its size and the writer
//! share this, so both keep the same.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::num::NonZeroU32;

use session::KeptMessage;

use super::{
    byte_count,
    render::{StepBytes, UserBytes},
    select::Selection,
};

/// The share of the input limit that kept steps, and kept messages, may each take.
const KEPT_SHARE: u64 = 8;
/// Most user messages a summary keeps.
const MAX_KEPT_MESSAGES: usize = 128;
/// The share of the input limit a summary may take, and its bounds in tokens.
const SUMMARY_SHARE: u64 = 16;
const MIN_SUMMARY_TOKENS: u64 = 768;
const MAX_SUMMARY_TOKENS: u64 = 8 * 1024;

/// The tokens a summary may take under the input limit `limit`.
pub(super) fn summary_tokens(limit: u64) -> u64 {
    (limit / SUMMARY_SHARE).clamp(MIN_SUMMARY_TOKENS, MAX_SUMMARY_TOKENS)
}

/// How bytes of a request count as tokens.
#[derive(Clone, Copy, Debug)]
pub(super) struct TokenRate {
    pub(super) tokens: u64,
    pub(super) bytes: u64,
}

impl TokenRate {
    /// Tokens of `bytes`, rounded down.
    pub(super) fn tokens(self, bytes: u64) -> u64 {
        share(bytes, self.tokens, self.bytes)
    }

    /// Bytes of `tokens`, rounded down.
    pub(super) fn bytes(self, tokens: u64) -> u64 {
        share(tokens, self.bytes, self.tokens)
    }
}

/// `amount` at `per` per `of`, rounded down; zero without a rate.
pub(super) fn share(amount: u64, per: u64, of: u64) -> u64 {
    let Some(share) = (u128::from(amount) * u128::from(per)).checked_div(u128::from(of)) else {
        return 0;
    };
    u64::try_from(share).unwrap_or(u64::MAX)
}

/// Which of the newest steps stay.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum KeepSteps {
    /// As many as their share holds: the summary makes room while the work goes on.
    Share,
    /// The latest alone: the user asked to summarise what was said.
    Latest,
}

/// What stays of a selection after a summary.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Keep {
    /// How many of the selection's oldest steps the summary covers.
    pub(super) covered: usize,
    /// Steps with a reply that stay.
    pub(super) replies: usize,
    /// Covered user messages that stay, oldest first.
    pub(super) messages: Vec<KeptMessage>,
    /// Their bytes.
    pub(super) message_bytes: u64,
    /// The tokens of everything that stays, with room for the summary.
    pub(super) tokens: u64,
}

impl Keep {
    /// Keeps the newest steps and user messages, each up to its share and all of it within
    /// half the input limit. The latest step always stays; the latest message is only cut.
    pub(super) fn of(selection: &Selection, which: KeepSteps, limit: u64, rate: TokenRate) -> Self {
        let root = selection.root.as_ref();
        let plan = root.map_or(0, |root| rate.tokens(byte_count(root.plan)));
        let fixed = rate
            .tokens(selection.instructions.saturating_add(selection.notes))
            .saturating_add(plan)
            .saturating_add(summary_tokens(limit));
        let steps = &selection.steps;
        let part = limit / KEPT_SHARE;

        let work = |step: &StepBytes| rate.tokens(step.work());
        let user = |step: &StepBytes| rate.tokens(step.user);
        let newest = steps.iter().rposition(|step| step.work() > 0);
        let latest = steps.iter().rposition(|step| step.user > 0);
        let latest_user = latest.and_then(|index| steps.get(index)).map_or(0, user);
        let mut covered = newest.unwrap_or(steps.len());
        let mut kept_work = newest.and_then(|index| steps.get(index)).map_or(0, work);
        let always = fixed.saturating_add(kept_work).saturating_add(latest_user);
        let room = part.min((limit / 2).saturating_sub(always).saturating_add(kept_work));
        let mut replies = usize::from(newest.is_some());
        let older = steps.iter().take(covered).enumerate().rev();
        for (index, step) in older.filter(|(_, step)| step.work() > 0) {
            let next = kept_work.saturating_add(work(step));
            if which == KeepSteps::Latest || next > room {
                break;
            }
            (kept_work, covered, replies) = (next, index, replies + 1);
        }
        // A turn kept from its first reply on stays whole, with the message that opened it.
        if let Some(turn) = steps.get(covered).map(|step| step.turn) {
            let before = steps.iter().take(covered).rev();
            covered -= before
                .take_while(|step| step.turn == turn && step.work() == 0)
                .count();
        }

        let in_place = steps.iter().skip(covered).map(user).sum::<u64>();
        let used = fixed.saturating_add(kept_work).saturating_add(in_place);
        let spare = (limit / 2).saturating_sub(used);
        let (messages, message_bytes) = keep_messages(
            candidates(selection, covered),
            in_place == 0,
            part.saturating_sub(in_place),
            spare,
            rate,
        );
        Self {
            covered,
            replies,
            messages,
            message_bytes,
            tokens: used.saturating_add(rate.tokens(message_bytes)),
        }
    }

    /// Whether the covered steps hold a reply, so there is something to summarise.
    pub(super) fn covers_work(&self, selection: &Selection) -> bool {
        let mut steps = selection.steps.iter().take(self.covered);
        steps.any(|step| step.work() > 0)
    }
}

/// The covered user messages, newest first: those of the steps, then those the root keeps.
/// Only what a person wrote: notes, plans and root texts are no messages of a step.
fn candidates(selection: &Selection, covered: usize) -> impl Iterator<Item = (KeptMessage, u64)> {
    let whole = |user: &UserBytes| {
        let message = KeptMessage {
            message: user.id,
            kept_bytes: None,
        };
        (message, user.bytes)
    };
    let steps = selection.steps.iter().take(covered).rev();
    let root = selection
        .root
        .iter()
        .flat_map(|root| root.kept.iter().rev());
    steps
        .flat_map(move |step| step.messages.iter().rev().map(whole))
        .chain(root.map(|kept| (kept.message, kept.bytes)))
}

/// Takes whole messages, newest first, until one no longer fits, and adds up their bytes. With
/// `always` the newest one stays anyway, cut to `part`.
fn keep_messages(
    candidates: impl Iterator<Item = (KeptMessage, u64)>,
    always: bool,
    part: u64,
    spare: u64,
    rate: TokenRate,
) -> (Vec<KeptMessage>, u64) {
    let mut kept = Vec::new();
    let mut used = 0_u64;
    let share = rate.bytes(part);
    for (mut message, mut bytes) in candidates.take(MAX_KEPT_MESSAGES) {
        let first = always && kept.is_empty();
        if first && bytes > share {
            let cut = NonZeroU32::new(u32::try_from(share).unwrap_or(u32::MAX));
            message.kept_bytes = Some(cut.unwrap_or(NonZeroU32::MIN));
            bytes = share;
        }
        let next = used.saturating_add(bytes);
        if !first && rate.tokens(next) > part.min(spare) {
            break;
        }
        used = next;
        kept.push(message);
    }
    kept.reverse();
    (kept, used)
}
