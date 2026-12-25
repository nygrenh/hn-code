//! A line that work waits in: [`line`] decides who goes next, this shell locks and wakes.
use crate::prelude::*;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use catalog::{ModelServer, QueueOrder, Revision};
use session_runtime::Asker;
use tokio::{
    sync::Notify,
    time::{Instant, sleep_until},
};

use line::{Line, Measured, PlaceId, Standing, Ticket};

mod line;

/// No task runs here: whoever waits also watches the clock.
pub(crate) struct SharedLine {
    line: Mutex<Line>,
    /// Wakes every waiter to look where it stands.
    changed: Notify,
}

/// The place of one piece of work, such as a turn; dropping it ends the work.
pub(crate) struct Place {
    shared: Arc<SharedLine>,
    id: PlaceId,
    asker: Asker,
}

/// A request in the line; dropping it leaves the line.
struct Waiter<'a> {
    place: &'a Place,
    ticket: Ticket,
    /// The slot was handed on, so there is nothing to give back.
    started: bool,
}

/// A slot in use; dropping it ends the request.
pub(crate) struct Slot {
    shared: Arc<SharedLine>,
    place: PlaceId,
}

impl SharedLine {
    /// A line for the requests at `server`.
    pub(crate) fn of_server(server: &ModelServer) -> Arc<Self> {
        Self::over(Line::of_server(server))
    }

    /// A line for `slots` that never change.
    pub(crate) fn with_slots(slots: usize) -> Arc<Self> {
        Self::over(Line::new(Some(slots), QueueOrder::ToEnd, Revision::MIN))
    }

    fn over(line: Line) -> Arc<Self> {
        Arc::new(Self {
            line: Mutex::new(line),
            changed: Notify::new(),
        })
    }

    /// Applies the settings of `server` at once; an older revision than the known one is ignored.
    pub(crate) fn configure(&self, server: &ModelServer) {
        self.change(|line, now| line.configure(server, now));
    }

    /// Refuses every waiter and later request; running requests go on.
    pub(crate) fn close(&self) {
        self.change(|line, _now| line.close());
    }

    /// Returns a place that has not joined yet.
    pub(crate) fn place(self: &Arc<Self>, asker: Asker) -> Place {
        Place {
            id: lock(&self.line).new_place(),
            shared: Arc::clone(self),
            asker,
        }
    }

    fn change<T>(&self, step: impl FnOnce(&mut Line, Instant) -> T) -> T {
        let result = step(&mut lock(&self.line), Instant::now());
        self.changed.notify_waiters();
        result
    }
}

impl Place {
    /// Waits for a slot. `ahead` hears how many requests must end first, once when it has to
    /// wait and then on every change. Dropping the future leaves the line at once.
    ///
    /// # Errors
    ///
    /// `ShuttingDown` when the line is closed.
    pub(crate) async fn wait(&self, ahead: &(dyn Fn(u32) + Send + Sync)) -> Result<Slot, Error> {
        let shared = &self.shared;
        let ticket = shared.change(|line, now| line.join(self.id, self.asker, now));
        let mut waiter = Waiter {
            place: self,
            ticket,
            started: false,
        };
        let mut reported = None;
        loop {
            // Listens before it looks, so no change in between is missed.
            let mut changed = std::pin::pin!(shared.changed.notified());
            changed.as_mut().enable();
            let standing = lock(&shared.line).standing(ticket, Instant::now());
            let (before, lent_at) = match standing {
                Standing::Granted => break,
                Standing::Closed => return Err(Error::shutting_down()),
                Standing::Waiting { ahead, lent_at } => (ahead, lent_at),
            };
            if reported != Some(before) {
                reported = Some(before);
                ahead(before);
            }
            tokio::select! {
                () = changed => {}
                () = sleep_until(lent_at.unwrap_or_else(Instant::now)), if lent_at.is_some() => {}
            }
        }
        waiter.started = true;
        Ok(Slot {
            shared: Arc::clone(shared),
            place: self.id,
        })
    }

    /// Ends the work for now; a later [`Self::wait`] joins the end of the line.
    pub(crate) fn give_up(&self) {
        self.shared.change(|line, now| line.give_up(self.id, now));
    }

    /// The request that holds the slot was sent now.
    pub(crate) fn request_sent(&self) {
        lock(&self.shared.line).sent(self.id, Instant::now());
    }

    /// Its answer began now; returns what was measured, if anything.
    pub(crate) fn answer_began(&self) -> Option<Measured> {
        lock(&self.shared.line).answered(self.id, Instant::now())
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.give_up();
    }
}

impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        if !self.started {
            let shared = &self.place.shared;
            shared.change(|line, now| line.withdraw(self.ticket, now));
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.shared
            .change(|line, now| line.release(self.place, now));
    }
}

// A panic under a lock leaves at worst a wrong count; the line goes on.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
