//! The queues of the model servers: all requests to one address share one limit and one
//! order, whichever profile, session or purpose they come from.
use crate::prelude::*;

use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use base::BoxFuture;
use catalog::ModelServer;
use id_base::ServerAddress;
use observe_base::tracing::debug;
use session_runtime::{ModelFamily, ModelPlace, ModelRequest, ResourcePermit, WaitedForBy};
use tokio::{
    sync::Notify,
    time::{Instant, sleep_until},
};

use crate::resources::refused;

use line::{Line, PlaceId, Standing, Ticket};

mod line;

/// One queue per model server. No task runs here: whoever waits also watches the clock.
#[derive(Default)]
pub(crate) struct ModelScheduler {
    servers: Mutex<Servers>,
}

#[derive(Default)]
struct Servers {
    by_address: HashMap<ServerAddress, Arc<Server>>,
    closed: bool,
}

struct Server {
    line: Mutex<Line>,
    /// Wakes every waiter to look where it stands.
    changed: Notify,
}

/// The place of one turn, summary or title.
struct Place {
    server: Arc<Server>,
    id: PlaceId,
    request: ModelRequest,
}

/// A request in the queue; dropping it leaves the queue.
struct Waiter<'a> {
    server: &'a Server,
    ticket: Ticket,
    /// The slot was handed on, so there is nothing to give back.
    started: bool,
}

/// A slot in use; dropping it ends the request.
struct Slot {
    server: Arc<Server>,
    /// Whose place the request used; `None` for one that nobody waits for.
    family: Option<ModelFamily>,
}

impl fmt::Debug for ModelScheduler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let servers = lock(&self.servers);
        formatter
            .debug_struct("ModelScheduler")
            .field("servers", &servers.by_address.len())
            .field("closed", &servers.closed)
            .finish()
    }
}

impl ModelScheduler {
    /// Applies the settings of `server` at once; an older revision than the known one is ignored.
    pub(crate) fn configure(&self, server: &ModelServer) {
        self.server(server)
            .change(|line, now| line.configure(server, now));
    }

    /// Returns a place that has not joined yet. A server nobody configured has the defaults of
    /// its address.
    pub(crate) fn place(&self, request: ModelRequest) -> Box<dyn ModelPlace> {
        let server = self.server(&ModelServer::with_defaults(request.server.clone()));
        let id = lock(&server.line).new_place();
        Box::new(Place {
            server,
            id,
            request,
        })
    }

    /// Refuses every waiter and later request; running requests go on.
    pub(crate) fn close(&self) {
        let mut servers = lock(&self.servers);
        servers.closed = true;
        for server in servers.by_address.values() {
            server.change(|line, _now| line.close());
        }
    }

    /// Returns the queue of the address of `server`, which starts with its settings.
    fn server(&self, server: &ModelServer) -> Arc<Server> {
        let mut servers = lock(&self.servers);
        if let Some(known) = servers.by_address.get(&server.address) {
            return Arc::clone(known);
        }
        let mut line = Line::new(server);
        if servers.closed {
            line.close();
        }
        let new = Arc::new(Server {
            line: Mutex::new(line),
            changed: Notify::new(),
        });
        servers
            .by_address
            .insert(server.address.clone(), Arc::clone(&new));
        new
    }
}

impl Server {
    fn change<T>(&self, step: impl FnOnce(&mut Line, Instant) -> T) -> T {
        let result = step(&mut lock(&self.line), Instant::now());
        self.changed.notify_waiters();
        result
    }
}

impl Place {
    async fn wait(&self, ahead: &(dyn Fn(u32) + Send + Sync)) -> Result<Slot, Error> {
        let (family, waited_for_by) = (self.request.family, self.request.waited_for_by);
        let joined = Instant::now();
        let ticket = self
            .server
            .change(|line, now| line.join(self.id, family, waited_for_by, now));
        let mut waiter = Waiter {
            server: &self.server,
            ticket,
            started: false,
        };
        let mut reported = None;
        loop {
            // Listens before it looks, so no change in between is missed.
            let mut changed = std::pin::pin!(self.server.changed.notified());
            changed.as_mut().enable();
            let standing = lock(&self.server.line).standing(ticket, Instant::now());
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
        if reported.is_some() {
            let waited_ms = joined.elapsed().as_millis();
            let ModelRequest {
                server,
                session,
                purpose,
                ..
            } = &self.request;
            debug!(%server, %session, ?purpose, waited_ms, "model request left the queue");
        }
        Ok(Slot {
            server: Arc::clone(&self.server),
            family: (waited_for_by == WaitedForBy::Person).then_some(family),
        })
    }
}

impl ModelPlace for Place {
    fn acquire<'a>(
        &'a self,
        ahead: &'a (dyn Fn(u32) + Send + Sync),
    ) -> BoxFuture<'a, Result<ResourcePermit, session_runtime::Error>> {
        Box::pin(async move {
            let slot = self.wait(ahead).await.map_err(refused)?;
            Ok(ResourcePermit::new(slot))
        })
    }

    fn give_up(&self) {
        self.server
            .change(|line, now| line.give_up(self.id, self.request.family, now));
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
            self.server
                .change(|line, now| line.withdraw(self.ticket, now));
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.server
            .change(|line, now| line.release(self.family, now));
    }
}

// A panic under a lock leaves at worst a wrong count; the queue goes on.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
