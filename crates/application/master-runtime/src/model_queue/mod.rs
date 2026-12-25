//! The queues of the model servers: all requests to one address share one limit and one
//! order, whichever profile, session or purpose they come from.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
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
use session_runtime::{ModelPlace, ModelRequest, ResourcePermit};
use tokio::time::Instant;

use crate::{
    resources::refused,
    shared_line::{Place, SharedLine},
};

/// One line per model server.
#[derive(Default)]
pub(crate) struct ModelScheduler {
    servers: Mutex<Servers>,
}

#[derive(Default)]
struct Servers {
    by_address: HashMap<ServerAddress, Arc<SharedLine>>,
    closed: bool,
}

/// The place of one turn, summary or title.
struct RequestPlace {
    place: Place,
    request: ModelRequest,
}

impl fmt::Debug for ModelScheduler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let servers = self.servers();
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
        self.line(server).configure(server);
    }

    /// Returns a place that has not joined yet. A server nobody configured has the defaults of
    /// its address.
    pub(crate) fn place(&self, request: ModelRequest) -> Box<dyn ModelPlace> {
        let line = self.line(&ModelServer::with_defaults(request.server.clone()));
        Box::new(RequestPlace {
            place: line.place(request.asker),
            request,
        })
    }

    /// Refuses every waiter and later request; running requests go on.
    pub(crate) fn close(&self) {
        let mut servers = self.servers();
        servers.closed = true;
        for line in servers.by_address.values() {
            line.close();
        }
    }

    /// Returns the line of the address of `server`, which starts with its settings.
    fn line(&self, server: &ModelServer) -> Arc<SharedLine> {
        let mut servers = self.servers();
        if let Some(known) = servers.by_address.get(&server.address) {
            return Arc::clone(known);
        }
        let line = SharedLine::of_server(server);
        if servers.closed {
            line.close();
        }
        servers
            .by_address
            .insert(server.address.clone(), Arc::clone(&line));
        line
    }

    fn servers(&self) -> MutexGuard<'_, Servers> {
        self.servers.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl ModelPlace for RequestPlace {
    fn acquire<'a>(
        &'a self,
        ahead: &'a (dyn Fn(u32) + Send + Sync),
    ) -> BoxFuture<'a, Result<ResourcePermit, session_runtime::Error>> {
        Box::pin(async move {
            let joined = Instant::now();
            let slot = self.place.wait(ahead).await.map_err(refused)?;
            let ModelRequest {
                server,
                session,
                purpose,
                ..
            } = &self.request;
            let waited_ms = joined.elapsed().as_millis();
            debug!(%server, %session, ?purpose, waited_ms, "model slot taken");
            Ok(ResourcePermit::new(slot))
        })
    }

    fn give_up(&self) {
        self.place.give_up();
    }

    fn request_sent(&self) {
        self.place.request_sent();
    }

    fn answer_began(&self) {
        if let Some(measured) = self.place.answer_began() {
            let server = &self.request.server;
            debug!(
                %server,
                reading = ?measured.reading,
                first_ms = measured.time.as_millis(),
                switch_ms = ?measured.switch.map(|cost| cost.as_millis()),
                "answer began"
            );
        }
    }
}

#[cfg(test)]
mod tests;
