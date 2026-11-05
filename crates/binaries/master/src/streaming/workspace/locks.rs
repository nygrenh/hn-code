use crate::prelude::*;

use super::*;

impl ExecutionRuntime {
    /// Serializes this session's tools and explicit workspace operations. Weak
    /// entries allow idle sessions to leave the in-memory registry.
    pub(super) async fn lock_workspace(
        &self,
        session_id: id_base::Id,
        cancellation: &OperationControl,
    ) -> Result<OwnedMutexGuard<()>, Error> {
        let mutex = {
            let mut locks = self
                .workspace_locks
                .lock()
                .map_err(|_error| master_err!(Lifecycle, "workspace lock registry is poisoned"))?;
            locks.retain(|_, value| value.strong_count() > 0);
            let key = session_id.to_string();
            if let Some(mutex) = locks.get(&key).and_then(Weak::upgrade) {
                mutex
            } else {
                if locks.len() >= MAX_ACTIVE_WORKSPACES {
                    return Err(master_err!(
                        Resource,
                        "workspace concurrency limit is reached"
                    ));
                }
                let mutex = Arc::new(Mutex::new(()));
                locks.insert(key, Arc::downgrade(&mutex));
                mutex
            }
        };
        let acquiring = tokio::time::timeout(TOOL_CALL_TIMEOUT, mutex.lock_owned());
        tokio::pin!(acquiring);
        loop {
            tokio::select! {
                result = &mut acquiring => return result.map_err(|error| master_err!(Lifecycle, "workspace lock deadline expired", error)),
                () = tokio::time::sleep(Duration::from_millis(10)) => if cancellation.is_cancelled() { return Err(master_err!(Model, "model tool execution was cancelled")); },
            }
        }
    }
}

impl ExecutionRuntime {
    /// Advisory leases reject another master using the same session checkout;
    /// the operating system releases them on process exit, so no stale PID
    /// journal can block restart. Lock filesystem work is supervised and joined.
    pub(super) async fn filesystem_lease(&self, path: PathBuf) -> Result<std::fs::File, Error> {
        crate::connection::run_owned_profile_task(&self.task_owner, move || {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)
                .map_err(io_error)?;
            file.try_lock().map_err(|error| {
                master_err!(Lifecycle, "workspace is in use by another master", error)
            })?;
            Ok(file)
        })
        .await
    }
}
