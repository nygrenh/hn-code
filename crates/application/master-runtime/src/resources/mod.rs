//! Master resources (S3-1 §2.4): counted `session-active` permits, FIFO-fair, and the queues of
//! the model servers. Processes are bounded by the executor's own slots alone (decision E-P4-1).
use crate::prelude::*;

use std::{fmt, sync::Arc};

use base::BoxFuture;
use session_runtime::{MasterResources, ModelPlace, ModelRequest, ResourcePermit};
use tokio::sync::Semaphore;
use work_queue::{Resource, ResourceRequest};

use crate::model_queue::ModelScheduler;

/// What sessions share. Closing it refuses every waiter and new request.
pub(crate) struct Resources {
    session_active: Arc<Semaphore>,
    models: ModelScheduler,
}

impl fmt::Debug for Resources {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Resources")
            .field("session_active", &self.session_active.available_permits())
            .field("models", &self.models)
            .finish()
    }
}

impl Resources {
    pub(crate) fn new(executing_sessions: usize) -> Self {
        Self {
            session_active: Arc::new(Semaphore::new(executing_sessions)),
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

    fn semaphore(&self, resource: &Resource) -> Result<Arc<Semaphore>, session_runtime::Error> {
        match resource {
            Resource::SessionActive => Ok(Arc::clone(&self.session_active)),
            Resource::Folder => Err(refused(master_runtime_err!(
                Internal,
                "the folder is a session resource"
            ))),
            Resource::Process => Err(refused(master_runtime_err!(
                Internal,
                "processes are bounded by the executor"
            ))),
        }
    }
}

impl MasterResources for Resources {
    fn acquire(
        &self,
        request: ResourceRequest,
    ) -> BoxFuture<'_, Result<ResourcePermit, session_runtime::Error>> {
        let semaphore = self.semaphore(request.resource());
        Box::pin(async move {
            let permit = semaphore?
                .acquire_owned()
                .await
                .map_err(|_closed| refused(Error::shutting_down()))?;
            Ok(ResourcePermit::new(permit))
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
