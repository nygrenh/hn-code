//! Commands on captured project environments.
//!
//! Repeating a command that already took effect changes nothing, so none takes an
//! idempotency key. A capture ends on its own; reading the environment shows how. A
//! dropped future leaves the change either committed or not made. Commands see it only
//! once it is committed; after a drop during the write they follow what the store has.
use crate::prelude::*;

use catalog::{Actor, Revision};
use exec::SourceReport;
use id_base::ProjectId;

use crate::{ActivateEnvironment, CaptureEnvironment, ConfigureEnvironment, EnvironmentView};

use super::MasterRuntime;

impl MasterRuntime {
    /// Reads a project's environment. Whether its source changed is not part of it; see
    /// [`Self::inspect_environment`].
    ///
    /// # Errors
    ///
    /// `Catalog` (`NotFound` on `Project`), `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn project_environment(
        &self,
        project_id: ProjectId,
    ) -> Result<EnvironmentView, Error> {
        self.environments.get(project_id).await
    }

    /// Replaces what the next capture reads. The active environment stays.
    ///
    /// # Errors
    ///
    /// `Catalog` (unknown or archived project, running capture), `StaleRevision`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn configure_environment(
        &self,
        command: ConfigureEnvironment,
    ) -> Result<EnvironmentView, Error> {
        self.environments.configure(command).await
    }

    /// Reads the inputs a capture would use now, without running the project's code.
    /// Bounded by `environment_check_deadline`. Nothing changes.
    ///
    /// # Errors
    ///
    /// `Catalog` (unknown or archived project, nothing configured), `Environment` when the
    /// inputs cannot be bound to the current commit, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn inspect_environment(&self, project_id: ProjectId) -> Result<SourceReport, Error> {
        self.environments.inspect(project_id).await
    }

    /// Runs the project's Nix code for exactly the approved source, in the background
    /// and within `environment_capture_deadline`. Returns once the attempt is committed;
    /// its end shows in the project feed. A finished capture is not in use until it is
    /// activated.
    ///
    /// # Errors
    ///
    /// `Catalog` (unknown or archived project, nothing configured, another capture runs),
    /// `Busy` when too many captures run, `Timeout`. The project's code never ran.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn capture_environment(
        &self,
        command: CaptureEnvironment,
        by: Actor,
    ) -> Result<EnvironmentView, Error> {
        self.environments.capture(&self.captures, command, by).await
    }

    /// Asks a running capture to stop and returns without waiting for its end.
    ///
    /// # Errors
    ///
    /// `Catalog` (nothing configured), `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn cancel_environment_capture(
        &self,
        project_id: ProjectId,
    ) -> Result<EnvironmentView, Error> {
        self.environments.cancel_capture(project_id).await
    }

    /// Makes every command from now on use exactly this capture. Calls that wait with
    /// another environment are refused.
    ///
    /// # Errors
    ///
    /// `Catalog` (unknown or archived project, unknown identity), `Environment` when the
    /// capture is not kept, or its source changed and that is not accepted, `Timeout`.
    /// The active environment stays.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn activate_environment(
        &self,
        command: ActivateEnvironment,
        by: Actor,
    ) -> Result<EnvironmentView, Error> {
        self.environments.activate(command, by).await
    }

    /// Returns the project to the baseline, forgets its configuration and captures, and
    /// stops a running capture.
    ///
    /// # Errors
    ///
    /// `Catalog` (unknown or archived project), `StaleRevision`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn clear_environment(
        &self,
        project_id: ProjectId,
        expected_revision: Revision,
    ) -> Result<EnvironmentView, Error> {
        self.environments.clear(project_id, expected_revision).await
    }
}
