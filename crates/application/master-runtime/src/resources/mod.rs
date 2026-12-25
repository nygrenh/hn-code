//! Master resources (S3-1 §2.4): counted `session-active` permits and the queues of the model
//! servers. Processes are bounded by the executor's own slots alone (decision E-P4-1).
use crate::prelude::*;

use std::{fmt, sync::Arc};

use base::BoxFuture;
use session_runtime::{Asker, MasterResources, ModelPlace, ModelRequest, ResourcePermit};

use crate::{
    model_queue::ModelScheduler,
    shared_line::{Place, SharedLine, Slot},
};

/// What sessions share. Closing it refuses every waiter and new request.
pub(crate) struct Resources {
    /// Sessions that work at the same time.
    session_active: Arc<SharedLine>,
    models: ModelScheduler,
}

/// One share of `session-active`. The place goes first, so the slot is free at once.
struct WorkPermit {
    _place: Place,
    _slot: Slot,
}

impl fmt::Debug for Resources {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Resources")
            .field("models", &self.models)
            .finish_non_exhaustive()
    }
}

impl Resources {
    pub(crate) fn new(executing_sessions: usize) -> Self {
        Self {
            session_active: SharedLine::with_slots(executing_sessions),
            models: ModelScheduler::default(),
        }
    }

    /// The queues of the model servers.
    pub(crate) fn models(&self) -> &ModelScheduler {
        &self.models
    }

    /// Refuses every waiter and later request; held permits stay valid until dropped.
    pub(crate) fn close(&self) {
        self.session_active.close();
        self.models.close();
    }
}

impl MasterResources for Resources {
    fn work_permit(
        &self,
        asker: Asker,
    ) -> BoxFuture<'_, Result<ResourcePermit, session_runtime::Error>> {
        Box::pin(async move {
            let place = self.session_active.place(asker);
            let slot = place.wait(&|_ahead| {}).await.map_err(refused)?;
            Ok(ResourcePermit::new(WorkPermit {
                _place: place,
                _slot: slot,
            }))
        })
    }

    fn model_place(&self, request: ModelRequest) -> Box<dyn ModelPlace> {
        self.models.place(request)
    }
}

/// Reports to a session why it does not get a resource.
pub(crate) fn refused(source: Error) -> session_runtime::Error {
    error_base::translate(
        source,
        session_runtime::ErrorKind::Port,
        "resource not granted",
    )
}
