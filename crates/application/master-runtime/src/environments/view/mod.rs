//! What callers name and see of a project's environment.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use catalog::{EnvironmentConfig, ProjectEnvironment, Revision, StalePolicy};
use id_base::ProjectId;
use integrity_base::{EnvironmentIdentity, SourceIdentity};

/// Whether `run_command` can use the project's environment.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum EnvironmentStatus {
    /// Nothing is active: commands get the baseline environment.
    Baseline,
    /// The active capture is kept. Its source is checked again at every command.
    Ready,
    /// The active capture is not kept on this machine; commands are refused.
    Unavailable,
}

/// A project's environment and whether commands can use it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EnvironmentView {
    /// The stored state; `None` when nothing is configured.
    pub environment: Option<ProjectEnvironment>,
    /// Whether the active environment is usable.
    pub status: EnvironmentStatus,
}

/// `ConfigureEnvironment`: what the next capture reads.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfigureEnvironment {
    /// The project.
    pub project_id: ProjectId,
    /// The revision the caller edited; `None` for a first configuration.
    pub expected_revision: Option<Revision>,
    /// The dev shell and the declared inputs.
    pub config: EnvironmentConfig,
}

/// `CaptureEnvironment`: runs the project's Nix code for exactly the inspected source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CaptureEnvironment {
    /// The project.
    pub project_id: ProjectId,
    /// The source the user saw and approved.
    pub source: SourceIdentity,
}

/// `ActivateEnvironment`: makes commands use exactly this capture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ActivateEnvironment {
    /// The project.
    pub project_id: ProjectId,
    /// The capture.
    pub identity: EnvironmentIdentity,
    /// Whether a changed source is accepted.
    pub stale: StalePolicy,
}
