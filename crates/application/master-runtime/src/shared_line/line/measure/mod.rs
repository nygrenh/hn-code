//! Times of requests, from which the cost of a switch follows.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::time::Duration;

use tokio::time::Instant;

use super::{Line, PlaceId, Reading};

/// A time to the first piece of an answer that was measured.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Measured {
    pub(crate) reading: Reading,
    pub(crate) time: Duration,
    /// What a switch costs, once enough was measured.
    pub(crate) switch: Option<Duration>,
}

impl Line {
    /// The running request of `place` was sent, so the server reads its conversation.
    pub(in crate::shared_line) fn sent(&mut self, place: PlaceId, now: Instant) {
        let slots = self.slots();
        if let Some(turn) = self.turns.get_mut(&place) {
            let reading = self.switch.reads(&turn.asker, slots);
            turn.sent = reading.map(|reading| (now, reading));
        }
    }

    /// The answer to the request of `place` began; says what was measured, if anything.
    pub(in crate::shared_line) fn answered(
        &mut self,
        place: PlaceId,
        now: Instant,
    ) -> Option<Measured> {
        self.limit?;
        let turn = self.turns.get_mut(&place)?;
        let (sent, reading) = turn.sent.take()?;
        let time = now.saturating_duration_since(sent);
        self.switch.add(reading, time);
        Some(Measured {
            reading,
            time,
            switch: self.switch.cost(),
        })
    }
}
