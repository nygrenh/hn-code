//! State every service shares: the data directory, ports, configuration and identity.
use crate::prelude::*;

use std::{fmt, future::Future, time::Duration};

use catalog::{BootEpoch, MasterStore};
use folder::RepositoryPath;
use id_base::{MasterId, ProjectId};

use crate::{
    DataDir, MasterPorts, RuntimeConfig, error::catalog_call, feeds::Feeds, pairing::InviteCodes,
    readers::ReadHandles,
};

/// Shared by the services of one runtime.
pub(crate) struct Shared {
    pub(crate) dir: DataDir,
    pub(crate) ports: MasterPorts,
    pub(crate) config: RuntimeConfig,
    pub(crate) master_id: MasterId,
    pub(crate) epoch: BootEpoch,
    pub(crate) feeds: Feeds,
    pub(crate) invite_codes: InviteCodes,
    pub(crate) readers: ReadHandles,
}

impl fmt::Debug for Shared {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Shared")
            .field("dir", &self.dir)
            .field("master_id", &self.master_id)
            .field("epoch", &self.epoch)
            .finish_non_exhaustive()
    }
}

impl Shared {
    pub(crate) fn store(&self) -> &dyn MasterStore {
        self.ports.master_store.as_ref()
    }

    pub(crate) fn deadline(&self) -> Duration {
        self.config.parts().store_op_deadline
    }

    /// Bounds a catalog call by `store_op_deadline`.
    pub(crate) async fn call<T>(
        &self,
        call: impl Future<Output = Result<T, catalog::Error>>,
        message: &'static str,
    ) -> Result<T, Error> {
        catalog_call(self.deadline(), call, message).await
    }

    /// Reads where a project's folder is.
    pub(crate) async fn project_folder(
        &self,
        project_id: ProjectId,
    ) -> Result<RepositoryPath, Error> {
        let project = self
            .call(self.store().get_project(project_id), "project read failed")
            .await?;
        RepositoryPath::new(project.repo_path.as_str()).map_err(|source| {
            master_runtime_err!(
                Invalid { field: "project" },
                "project folder is invalid",
                source
            )
        })
    }

    /// Runs blocking work on the pool.
    pub(crate) async fn blocking<T, F>(&self, task: &'static str, work: F) -> Result<T, Error>
    where
        F: FnOnce() -> Result<T, Error> + Send + 'static,
        T: Send + 'static,
    {
        self.ports
            .pool
            .run(task, work)
            .await
            .map_err(|source| Error::runtime(source, "blocking work did not run"))?
    }
}
