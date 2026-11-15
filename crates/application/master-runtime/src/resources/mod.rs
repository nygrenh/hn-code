//! Master resources (S3-1 §2.4): counted `session-active` and `model(profile)` permits and
//! exclusive `repo(project)` locks, all FIFO-fair. Processes are bounded by the executor's
//! own slots alone (decision E-P4-1).
use crate::prelude::*;

use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex, PoisonError},
};

use base::BoxFuture;
use id_base::{ProfileId, ProjectId};
use session_runtime::{MasterResources, ResourcePermit};
use tokio::sync::Semaphore;
use work_queue::{Resource, ResourceRequest};

/// The master's resource semaphores. Closing them refuses every waiter and new request.
pub(crate) struct Resources {
    session_active: Arc<Semaphore>,
    per_profile: usize,
    models: Mutex<HashMap<ProfileId, Arc<Semaphore>>>,
    repos: Mutex<HashMap<ProjectId, Arc<Semaphore>>>,
}

impl fmt::Debug for Resources {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Resources")
            .field("session_active", &self.session_active.available_permits())
            .field("per_profile", &self.per_profile)
            .finish_non_exhaustive()
    }
}

impl Resources {
    pub(crate) fn new(executing_sessions: usize, per_profile: usize) -> Self {
        Self {
            session_active: Arc::new(Semaphore::new(executing_sessions)),
            per_profile,
            models: Mutex::new(HashMap::new()),
            repos: Mutex::new(HashMap::new()),
        }
    }

    /// Refuses every waiter and later request; held permits stay valid until dropped.
    pub(crate) fn close(&self) {
        self.session_active.close();
        for semaphore in lock(&self.models).values() {
            semaphore.close();
        }
        for semaphore in lock(&self.repos).values() {
            semaphore.close();
        }
    }

    /// Takes `repo(project)` for master-side git work such as a session delete.
    pub(crate) async fn repo(
        &self,
        project: ProjectId,
    ) -> Result<tokio::sync::OwnedSemaphorePermit, Error> {
        let semaphore = keyed(&self.repos, project, 1, || self.session_active.is_closed());
        semaphore
            .acquire_owned()
            .await
            .map_err(|_closed| Error::shutting_down())
    }

    fn semaphore(&self, resource: &Resource) -> Result<Arc<Semaphore>, session_runtime::Error> {
        match resource {
            Resource::SessionActive => Ok(Arc::clone(&self.session_active)),
            Resource::Model(profile) => Ok(keyed(&self.models, *profile, self.per_profile, || {
                self.session_active.is_closed()
            })),
            Resource::Repo(project) => Ok(keyed(&self.repos, *project, 1, || {
                self.session_active.is_closed()
            })),
            Resource::Worktree => Err(port_error(master_runtime_err!(
                Internal,
                "the worktree is a session resource"
            ))),
            Resource::Process => Err(port_error(master_runtime_err!(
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
                .map_err(|_closed| port_error(Error::shutting_down()))?;
            Ok(ResourcePermit::new(permit))
        })
    }
}

fn keyed<K: Eq + std::hash::Hash>(
    map: &Mutex<HashMap<K, Arc<Semaphore>>>,
    key: K,
    permits: usize,
    closed: impl FnOnce() -> bool,
) -> Arc<Semaphore> {
    let mut map = lock(map);
    let semaphore = Arc::clone(
        map.entry(key)
            .or_insert_with(|| Arc::new(Semaphore::new(permits))),
    );
    // A semaphore created after close must refuse too.
    if closed() {
        semaphore.close();
    }
    semaphore
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn port_error(source: Error) -> session_runtime::Error {
    error_base::translate(
        source,
        session_runtime::ErrorKind::Port,
        "resource not granted",
    )
}
