//! What a turn, summary or title holds of the things all sessions share, and the one order in
//! which it takes them.
//!
//! The model slot comes first, `session-active` second. Whoever has to queue for the model
//! gives its share of `session-active` back before it waits, so nothing that holds
//! `session-active` ever waits for a model slot. A model slot whose holder waits for
//! `session-active` therefore waits only for work that goes on: there is no deadlock.
//! A free model slot is taken with the share still held, without a trip through that line.
use crate::prelude::*;

use std::{
    fmt,
    future::{Future, poll_fn},
    pin::pin,
    sync::{Arc, Mutex, PoisonError},
};

use turn_engine::TurnPhase;

use crate::{
    ModelPlace, ResourcePermit, WorkOrigin,
    active_slot::{ActiveGuard, ActiveSlot},
};

/// The slots of one turn, summary or title. Queued for the model or parked, it holds none.
pub(crate) struct WorkSlots {
    active: ActiveSlot,
    /// Whose work it is, for the line of `session-active`.
    origin: WorkOrigin,
    share: Arc<Mutex<Option<ActiveGuard>>>,
    /// Its place in the queue of its model server.
    place: Box<dyn ModelPlace>,
    model: Mutex<Option<ResourcePermit>>,
}

impl WorkSlots {
    /// Work of `origin` that already has a share.
    pub(crate) fn new(
        active: ActiveSlot,
        origin: WorkOrigin,
        share: ActiveGuard,
        place: Box<dyn ModelPlace>,
    ) -> Self {
        Self {
            active,
            origin,
            share: Arc::new(Mutex::new(Some(share))),
            place,
            model: Mutex::new(None),
        }
    }

    /// The same work at another model server. It holds one share of `session-active` for both, and
    /// must never hold a model slot of both.
    pub(crate) fn at(&self, place: Box<dyn ModelPlace>) -> Self {
        Self {
            active: self.active.clone(),
            origin: self.origin,
            share: Arc::clone(&self.share),
            place,
            model: Mutex::new(None),
        }
    }

    /// Gives everything back at once, because the work now waits for someone.
    pub(crate) fn give_back(&self) {
        self.leave_model();
        set(&self.share, None);
    }

    /// Gives up the slot and the place at the model server; the next request joins the queue.
    pub(crate) fn leave_model(&self) {
        self.place.give_up();
        self.end_request();
    }

    /// Gives the model slot back after a request and keeps the place.
    pub(crate) fn end_request(&self) {
        set(&self.model, None);
    }

    /// A request is sent now, if a model slot is held.
    pub(crate) fn request_sent(&self) {
        if is_set(&self.model) {
            self.place.request_sent();
        }
    }

    /// The first piece of its answer arrived now.
    pub(crate) fn answer_began(&self) {
        self.place.answer_began();
    }

    /// Takes a share of `session-active`; returns at once while it is held.
    ///
    /// # Errors
    ///
    /// As [`ActiveSlot::share`]. There is no deadline; dropping the future leaves the line.
    pub(crate) async fn take_active(&self) -> Result<(), Error> {
        if is_set(&self.share) {
            return Ok(());
        }
        let share = self.active.share(self.origin).await?;
        set(&self.share, Some(share));
        Ok(())
    }

    /// Takes a model slot, then `session-active` if it was given back meanwhile. `waits` hears
    /// what it waits for, first when it has to and then on every change.
    ///
    /// # Errors
    ///
    /// `Port` when the master grants nothing any more. Has no deadline. After an error or a
    /// dropped future no model slot is held.
    pub(crate) async fn next_request(
        &self,
        waits: &(dyn Fn(TurnPhase) + Send + Sync),
    ) -> Result<(), Error> {
        let queued = |ahead| {
            set(&self.share, None);
            waits(TurnPhase::QueuedForModel { ahead });
        };
        let permit = self.place.acquire(&queued).await?;
        when_pending(self.take_active(), || waits(TurnPhase::WaitingForResource)).await?;
        set(&self.model, Some(permit));
        Ok(())
    }
}

impl fmt::Debug for WorkSlots {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WorkSlots")
            .field("active", &is_set(&self.share))
            .field("model", &is_set(&self.model))
            .finish_non_exhaustive()
    }
}

/// Awaits `wait` and calls `pending` once, when it does not finish at once.
pub(crate) async fn when_pending<F: Future>(wait: F, pending: impl FnOnce()) -> F::Output {
    let mut wait = pin!(wait);
    let mut pending = Some(pending);
    poll_fn(|context| {
        let polled = wait.as_mut().poll(context);
        if polled.is_pending()
            && let Some(pending) = pending.take()
        {
            pending();
        }
        polled
    })
    .await
}

fn set<T>(slot: &Mutex<Option<T>>, value: Option<T>) {
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = value;
}

fn is_set<T>(slot: &Mutex<Option<T>>) -> bool {
    let slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
    slot.is_some()
}
