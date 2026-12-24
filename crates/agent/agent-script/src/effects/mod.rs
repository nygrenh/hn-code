//! The table of calls a script made, and the rule that lets an effect start.
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Memory one held call costs beyond its arguments.
const INTENT_OVERHEAD: usize = 1024;

/// Whether a call can change anything outside hn-code.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CallKind {
    /// Reads only; starts at its call.
    Read,
    /// May change something; starts only when [`may_start`] allows it.
    Effect,
}

/// A call the helper announced and the engine does not know yet.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Intent {
    /// The helper's number for the call.
    pub call_id: u64,
    /// The callable name.
    pub name: String,
    /// The JSON arguments.
    pub args: String,
    /// What the syntax tree proves about the call's value.
    pub site: CallSite,
    /// Where the call is in the source.
    pub range: SourceRange,
    /// Whether the call may change something.
    pub kind: CallKind,
}

/// The effect release rule.
///
/// An effect starts at its call when the call is the operand of an `await`,
/// and otherwise only when the script blocks on the very `asyncio.gather` the
/// call is a direct argument of. `blocked` is that reported await, if any.
pub fn may_start(site: CallSite, range: SourceRange, blocked: Option<SourceRange>) -> bool {
    match site {
        CallSite::Awaited => true,
        CallSite::Gathered { await_range, .. } => {
            await_range.contains(range) && blocked == Some(await_range)
        }
        CallSite::Unproven => false,
    }
}

/// Calls waiting for admission, in order, and effects held back until released.
#[derive(Debug)]
pub struct Intents {
    held: BTreeMap<u64, Intent>,
    queue: VecDeque<Intent>,
    bytes: usize,
    limit: usize,
}

impl Intents {
    /// Creates an empty table holding at most `limit` bytes of calls.
    pub const fn new(limit: usize) -> Self {
        Self {
            held: BTreeMap::new(),
            queue: VecDeque::new(),
            bytes: 0,
            limit,
        }
    }

    /// Takes a call: queues it if it may start now, holds it otherwise.
    ///
    /// Gives the call back when the table is full.
    pub fn offer(&mut self, intent: Intent) -> Result<(), Intent> {
        let bytes = self.bytes.saturating_add(cost(&intent));
        if bytes > self.limit {
            return Err(intent);
        }
        self.bytes = bytes;
        if intent.kind == CallKind::Read || may_start(intent.site, intent.range, None) {
            self.queue.push_back(intent);
        } else {
            self.held.insert(intent.call_id, intent);
        }
        Ok(())
    }

    /// Queues the effects that blocking on `await_range` releases, in call order.
    pub fn blocked(&mut self, await_range: SourceRange) {
        let released = self
            .held
            .values()
            .filter(|intent| may_start(intent.site, intent.range, Some(await_range)))
            .map(|intent| (intent.call_id, intent.site, intent.range))
            .collect::<Vec<_>>();
        // One evaluation of a gather makes each plain argument once. A second one
        // is left over from an evaluation that failed, and nothing tells them apart.
        let mut seen = BTreeSet::new();
        let ambiguous = released.iter().any(|(_, site, range)| {
            !matches!(site, CallSite::Gathered { repeats: true, .. })
                && !seen.insert((range.start, range.end))
        });
        if ambiguous {
            return;
        }
        for (call_id, _, _) in released {
            self.queue.extend(self.held.remove(&call_id));
        }
    }

    /// Takes the next call to submit.
    pub fn pop(&mut self) -> Option<Intent> {
        let intent = self.queue.pop_front()?;
        self.bytes = self.bytes.saturating_sub(cost(&intent));
        Some(intent)
    }

    /// Returns the calls that wait for admission.
    pub fn queued(&self) -> impl Iterator<Item = &Intent> {
        self.queue.iter()
    }

    /// Returns the effects that never started, in call order.
    pub fn unstarted_effects(&self) -> impl Iterator<Item = &Intent> {
        let queued = self
            .queue
            .iter()
            .filter(|intent| intent.kind == CallKind::Effect);
        self.held.values().chain(queued)
    }
}

fn cost(intent: &Intent) -> usize {
    INTENT_OVERHEAD
        .saturating_add(intent.name.len())
        .saturating_add(intent.args.len())
}

#[cfg(test)]
mod tests;
