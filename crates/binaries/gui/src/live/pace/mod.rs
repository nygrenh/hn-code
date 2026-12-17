//! Paces published state towards the UI: the latest wins, events pass at once and in order.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Duration;

use tokio::time::{Instant, sleep_until};

/// Least time between two states sent as they are published.
pub(super) const SNAPSHOT_INTERVAL: Duration = Duration::from_millis(33);

/// State that is replaced as it is published.
pub(super) trait Published {
    type State;
    /// Waits for a publish not waited for yet; false once the publisher stopped. Cancel-safe.
    async fn changed(&mut self) -> bool;
    /// The newest state and its version, which grows with each publish.
    fn latest(&self) -> (u64, Self::State);
}

/// The publisher's events.
pub(super) trait Events {
    type Event;
    /// The next event; `None` once the publisher stopped. Cancel-safe.
    async fn next(&mut self) -> Option<Self::Event>;
}

/// What goes to the UI next.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum Step<S, E> {
    State(S),
    Event(E),
    /// The publisher stopped; nothing follows.
    Stopped,
}

pub(super) struct Pacer<P, E: Events> {
    published: P,
    events: E,
    /// Events the UI does nothing with; every other one reads the state.
    ignored: fn(&E::Event) -> bool,
    /// The version last sent.
    sent: Option<u64>,
    /// Earliest time of the next paced state.
    due: Instant,
    /// A publish waits for `due`.
    waiting: bool,
    /// The publisher publishes no more; its events may still be queued.
    closed: bool,
    /// Follows the state just sent.
    held: Option<E::Event>,
    ended: bool,
}

impl<P: Published, E: Events> Pacer<P, E> {
    pub(super) fn new(published: P, events: E, ignored: fn(&E::Event) -> bool) -> Self {
        Self {
            published,
            events,
            ignored,
            sent: None,
            due: Instant::now(),
            waiting: false,
            closed: false,
            held: None,
            ended: false,
        }
    }

    /// The newest state if it was not sent yet, marking it sent.
    fn unsent(&mut self) -> Option<P::State> {
        self.waiting = false;
        let (version, state) = self.published.latest();
        if self.sent.is_some_and(|sent| version <= sent) {
            return None;
        }
        let skipped = self
            .sent
            .map_or(0, |sent| version.saturating_sub(sent).saturating_sub(1));
        if skipped > 0 {
            tracing::debug!(target: "hn_code_gui::perf", skipped, "published states not sent");
        }
        self.sent = Some(version);
        self.due = Instant::now() + SNAPSHOT_INTERVAL;
        Some(state)
    }

    /// The first call returns the current state. Not cancel-safe.
    pub(super) async fn next(&mut self) -> Step<P::State, E::Event> {
        if self.sent.is_none()
            && let Some(state) = self.unsent()
        {
            return Step::State(state);
        }
        loop {
            if let Some(event) = self.held.take() {
                return Step::Event(event);
            }
            if self.ended {
                return self.unsent().map_or(Step::Stopped, Step::State);
            }
            tokio::select! {
                () = sleep_until(self.due), if self.waiting => {
                    if let Some(state) = self.unsent() {
                        return Step::State(state);
                    }
                }
                open = self.published.changed(), if !self.waiting && !self.closed => {
                    self.waiting = open;
                    self.closed = !open;
                }
                event = self.events.next() => match event {
                    Some(event) if (self.ignored)(&event) => {}
                    Some(event) => {
                        if let Some(state) = self.unsent() {
                            self.held = Some(event);
                            return Step::State(state);
                        }
                        return Step::Event(event);
                    }
                    None => self.ended = true,
                },
            }
        }
    }
}

#[cfg(test)]
mod tests;
