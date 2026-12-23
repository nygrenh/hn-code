//! The turn budget while a script runs, paused while any approval is pending.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use tokio::{sync::Notify, time::Instant};

#[derive(Debug)]
struct Budget {
    deadline: Instant,
    paused: Duration,
    pending: usize,
    since: Option<Instant>,
    closed: bool,
}

/// Credits the union of approval waits: overlapping waits count once.
pub(super) struct Clock {
    state: Mutex<Budget>,
    changed: Notify,
}

impl Clock {
    pub(super) fn new(deadline: Instant) -> Self {
        Self {
            state: Mutex::new(Budget {
                deadline,
                paused: Duration::ZERO,
                pending: 0,
                since: None,
                closed: false,
            }),
            changed: Notify::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, Budget> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts one approval as pending until the guard drops.
    pub(super) fn pause(&self) -> Pause<'_> {
        let mut state = self.state();
        if state.pending == 0 && !state.closed {
            state.since = Some(Instant::now());
        }
        state.pending += 1;
        self.changed.notify_one();
        Pause(self)
    }

    fn credit(state: &mut Budget) {
        if let Some(since) = state.since.take() {
            let duration = since.elapsed();
            state.paused += duration;
            state.deadline += duration;
        }
    }

    /// Ends an open pause now and allows no new one; the script is being cut off.
    pub(super) fn close(&self) {
        let mut state = self.state();
        Self::credit(&mut state);
        state.closed = true;
    }

    /// The live deadline; `None` while paused.
    pub(super) fn deadline(&self) -> Option<Instant> {
        let state = self.state();
        state.since.is_none().then_some(state.deadline)
    }

    /// Resolves when a pause began or ended.
    pub(super) async fn changed(&self) {
        self.changed.notified().await;
    }

    /// Ends the clock and returns the moved deadline and the paused time.
    pub(super) fn finish(&self) -> (Instant, Duration) {
        self.close();
        let state = self.state();
        (state.deadline, state.paused)
    }
}

/// One pending approval.
pub(super) struct Pause<'a>(&'a Clock);

impl Drop for Pause<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.pending = state.pending.saturating_sub(1);
        if state.pending == 0 {
            Clock::credit(&mut state);
        }
        self.0.changed.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use proptest::prelude::{ProptestConfig, prop_assert_eq, proptest};

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]
        #[test]
        fn credited_time_is_the_measure_of_the_union_of_waits(
            waits in proptest::collection::vec((0_u64..200, 1_u64..60), 1..12),
            cut in 1_u64..260,
        ) {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .start_paused(true)
                .build()
                .expect("runtime");
            let (moved, paused) = runtime.block_on(async {
                let start = Instant::now();
                let deadline = start + Duration::from_secs(1000);
                let clock = Clock::new(deadline);
                let mut open: Vec<Option<Pause<'_>>> = waits.iter().map(|_| None).collect();
                for second in 0..260 {
                    if second == cut {
                        clock.close();
                    }
                    for (slot, (from, length)) in open.iter_mut().zip(&waits) {
                        if second == *from {
                            *slot = Some(clock.pause());
                        }
                        if second == from + length {
                            *slot = None;
                        }
                    }
                    tokio::time::advance(Duration::from_secs(1)).await;
                }
                let (end, paused) = clock.finish();
                (end - deadline, paused)
            });
            let union = (0..cut)
                .filter(|second| waits.iter().any(|(from, len)| (*from..from + len).contains(second)))
                .count() as u64;
            prop_assert_eq!(paused, Duration::from_secs(union));
            prop_assert_eq!(moved, paused);
        }
    }
}
