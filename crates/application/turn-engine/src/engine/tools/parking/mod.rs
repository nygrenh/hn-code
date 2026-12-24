//! Decides what a turn holds while its script waits: nothing that others need. The turn's own
//! slots, and their order, are those of the port behind [`Hold`].
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use agent::{
    Hold, ScriptWork,
    re_exports::{BoxFuture, CancellationToken},
};

use super::clock::{Clock, Pause};

/// Counts who works on a script and who waits for someone outside the turn.
#[derive(Default)]
struct State {
    working: usize,
    waiting: usize,
    /// Everything was given back; work goes on only after [`Parking::take`].
    parked: bool,
    /// The slot of the running script.
    script: Option<Arc<dyn Hold>>,
}

/// The slots a turn holds while its script runs. Once nothing works and something waits
/// for an answer, the turn is parked and every slot is given back.
pub(super) struct Parking<'a> {
    /// The turn's own slot, held when the script starts.
    turn: &'a dyn Hold,
    clock: &'a Clock,
    /// Fires when the script is cut off; it then waits for no slot.
    cut: &'a CancellationToken,
    state: Mutex<State>,
    /// Several calls may go on at once; one of them takes the slots for all.
    taking: tokio::sync::Mutex<()>,
}

impl<'a> Parking<'a> {
    pub(super) fn new(turn: &'a dyn Hold, clock: &'a Clock, cut: &'a CancellationToken) -> Self {
        Self {
            turn,
            clock,
            cut,
            state: Mutex::default(),
            taking: tokio::sync::Mutex::new(()),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts one more worker. Only something that works may start it, so nothing is taken.
    pub(super) fn work(&self) -> Work<'_> {
        self.state().working += 1;
        Work {
            parking: self,
            share: Mutex::new(Share::Working),
        }
    }

    /// Forgets the slot of a script that ended.
    pub(super) fn end_script(&self) {
        self.state().script = None;
    }

    fn move_share(&self, from: Option<&Share<'_>>, to: Option<&Share<'_>>) {
        let mut state = self.state();
        if let Some(count) = from.and_then(|share| share.count(&mut state)) {
            *count = count.saturating_sub(1);
        }
        if let Some(count) = to.and_then(|share| share.count(&mut state)) {
            *count += 1;
        }
        if state.working == 0 && state.waiting > 0 {
            state.parked = true;
            self.turn.give_back();
            if let Some(script) = &state.script {
                script.give_back();
            }
        }
    }

    /// Takes every slot of a parked turn, always in this order, with the budget paused.
    /// A dropped take leaves the turn parked; the next one or the turn's end settles it.
    async fn take(&self) -> Result<(), agent::Error> {
        let _line = self.taking.lock().await;
        if !self.state().parked {
            return Ok(());
        }
        let _pause = self.clock.pause();
        self.turn.take().await?;
        let script = self.state().script.clone();
        if let Some(script) = script {
            script.take().await?;
        }
        self.state().parked = false;
        Ok(())
    }
}

/// What one worker does now.
enum Share<'a> {
    Working,
    /// It waits for other workers of the same script.
    Resting,
    /// It waits for someone outside the turn; the budget is paused.
    Waiting(#[expect(dead_code, reason = "held for its drop")] Pause<'a>),
}

impl Share<'_> {
    fn count<'s>(&self, state: &'s mut State) -> Option<&'s mut usize> {
        match self {
            Self::Working => Some(&mut state.working),
            Self::Resting => None,
            Self::Waiting(_) => Some(&mut state.waiting),
        }
    }
}

/// One worker of a script: the script itself or one of its calls. Dropping it ends its share.
pub(super) struct Work<'a> {
    parking: &'a Parking<'a>,
    share: Mutex<Share<'a>>,
}

impl<'a> Work<'a> {
    fn share(&self) -> MutexGuard<'_, Share<'a>> {
        self.share.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, next: Share<'a>) {
        let mut share = self.share();
        self.parking.move_share(Some(&*share), Some(&next));
        *share = next;
    }

    /// Waits for someone outside the turn from now until [`Self::go_on`] or the drop.
    pub(super) fn wait(&self) {
        self.set(Share::Waiting(self.parking.clock.pause()));
    }

    /// Works again, once the turn holds everything it needs.
    ///
    /// # Errors
    ///
    /// The error of a slot that cannot be granted any more.
    pub(super) async fn go_on(&self) -> Result<(), agent::Error> {
        self.set(Share::Working);
        self.parking.take().await
    }
}

impl Drop for Work<'_> {
    fn drop(&mut self) {
        self.parking.move_share(Some(&*self.share()), None);
    }
}

impl ScriptWork for Work<'_> {
    fn hold(&self, slot: Arc<dyn Hold>) {
        self.parking.state().script = Some(slot);
    }

    fn rest(&self) {
        self.set(Share::Resting);
    }

    fn resume(&self) -> BoxFuture<'_, Result<(), agent::Error>> {
        Box::pin(async {
            tokio::select! {
                biased;
                taken = self.go_on() => taken,
                () = self.parking.cut.cancelled() => Err(agent::Error::new(
                    agent::ErrorKind::Cancelled,
                    "the script was ended while it waited to go on",
                )),
            }
        })
    }
}

#[cfg(test)]
mod tests;
