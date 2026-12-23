//! Captured command environments of projects (0x0221-0x0229).
//!
//! Repeating a request that already took effect changes nothing, so none carries an
//! idempotency key. Only names of variables are sent, never values.
use crate::prelude::*;

use id_base::ProjectId;
use serde::{Deserialize, Serialize};

use crate::types::{EnvironmentProblemW, EnvironmentStatusW, UnixMillis, WireActor, WireDigest};
use crate::validate::{BoundReason, bound, count, text};

/// Most declared input paths, the flake files not counted.
pub const MAX_ENVIRONMENT_INPUTS: usize = 32;
/// Most files an [`EnvironmentSource`] lists; it always counts all of them.
pub const MAX_ENVIRONMENT_FILES: usize = 128;
/// Most bytes of one list of paths or names.
pub const MAX_ENVIRONMENT_TEXT: usize = 8 * 1_024;
/// Most bytes of the message of a failed capture.
pub const MAX_ENVIRONMENT_MESSAGE: usize = 512;
const MAX_VARIABLES: usize = 64;
const MAX_LABEL: usize = 64;
const MAX_INPUT: usize = 1_024;
/// They belong to every input set.
const FLAKE_FILES: [&str; 2] = ["flake.nix", "flake.lock"];

/// Reads a project's environment (0x0221).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetProjectEnvironment {
    /// The project.
    pub project_id: ProjectId,
}

/// A project's environment after a read or a change (0x0222).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectEnvironmentInfo {
    /// The project.
    pub project_id: ProjectId,
    /// Whether commands can use the active environment.
    pub status: EnvironmentStatusW,
    /// The stored state; `None` when nothing is configured.
    pub environment: Option<EnvironmentStateW>,
}

impl Validate for ProjectEnvironmentInfo {
    fn validate(&self) -> Result<(), Error> {
        self.environment.validate()
    }
}

/// The stored state of a project's environment.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentStateW {
    /// Revision for `ConfigureEnvironment` and `ClearEnvironment` preconditions.
    pub revision: u32,
    /// Dev shell of the next capture.
    pub shell: String,
    /// Declared input paths of the next capture, without the flake files.
    pub inputs: Vec<String>,
    /// The newest capture; not in use until it is activated.
    pub captured: Option<CapturedEnvironmentW>,
    /// What commands use; `None` is the baseline.
    pub active: Option<Box<ActiveEnvironmentW>>,
    /// The current or last capture attempt.
    pub capture: EnvironmentCaptureW,
    /// Last change.
    pub updated_at_ms: UnixMillis,
}

impl Validate for EnvironmentStateW {
    fn validate(&self) -> Result<(), Error> {
        text("shell", &self.shell, 1, MAX_LABEL)?;
        inputs(&self.inputs)?;
        self.captured.validate()?;
        if let Some(active) = &self.active {
            active.validate()?;
        }
        self.capture.validate()
    }
}

/// One capture.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapturedEnvironmentW {
    /// What a command gets.
    pub identity: WireDigest,
    /// The source it was built from.
    pub source: WireDigest,
    /// The dev shell it was built from.
    pub shell: String,
    /// The declared input paths it was built from, without the flake files.
    pub inputs: Vec<String>,
    /// The commit the source was read from, at most 64 bytes.
    pub commit: String,
    /// The system it was built for, at most 64 bytes.
    pub system: String,
    /// Names of its variables, at most 64.
    pub variables: Vec<String>,
    /// Capture time.
    pub captured_at_ms: UnixMillis,
}

impl Validate for CapturedEnvironmentW {
    fn validate(&self) -> Result<(), Error> {
        text("shell", &self.shell, 1, MAX_LABEL)?;
        inputs(&self.inputs)?;
        text("commit", &self.commit, 1, MAX_LABEL)?;
        text("system", &self.system, 1, MAX_LABEL)?;
        texts("variables", &self.variables, MAX_VARIABLES, 128)
    }
}

/// The capture commands use.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActiveEnvironmentW {
    /// The capture.
    pub captured: CapturedEnvironmentW,
    /// Whether a changed source is accepted.
    pub stale: StaleSource,
    /// Activation time.
    pub activated_at_ms: UnixMillis,
    /// Who activated it.
    pub activated_by: WireActor,
}

impl Validate for ActiveEnvironmentW {
    fn validate(&self) -> Result<(), Error> {
        self.captured.validate()
    }
}

/// Whether a changed source refuses commands. Variant order is append-only.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum StaleSource {
    /// Commands need an unchanged source.
    Refuse,
    /// The user accepted this exact capture although its source changed.
    Accept,
}

/// A capture attempt. Variant order is append-only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum EnvironmentCaptureW {
    /// None since the last success.
    Idle,
    /// One runs.
    Running {
        /// The approved source.
        source: WireDigest,
        /// Start time.
        at_ms: UnixMillis,
        /// Who approved it.
        by: WireActor,
    },
    /// The last one failed.
    Failed {
        /// Why.
        problem: EnvironmentProblemW,
        /// One line without secrets, at most 512 bytes.
        message: String,
        /// End time.
        at_ms: UnixMillis,
    },
}

impl Validate for EnvironmentCaptureW {
    fn validate(&self) -> Result<(), Error> {
        match self {
            Self::Idle | Self::Running { .. } => Ok(()),
            Self::Failed { message, .. } => text("message", message, 1, MAX_ENVIRONMENT_MESSAGE),
        }
    }
}

/// Sets what the next capture reads; the active environment stays (0x0223).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigureEnvironment {
    /// The project.
    pub project_id: ProjectId,
    /// Revision precondition; `None` for a first configuration.
    pub expected_revision: Option<u32>,
    /// Dev shell name.
    pub shell: String,
    /// Declared input paths relative to the project folder.
    pub inputs: Vec<String>,
}

impl Validate for ConfigureEnvironment {
    fn validate(&self) -> Result<(), Error> {
        text("shell", &self.shell, 1, MAX_LABEL)?;
        inputs(&self.inputs)
    }
}

/// Reads what a capture would use, without running the project's code (0x0224).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InspectEnvironment {
    /// The project.
    pub project_id: ProjectId,
}

/// What a capture would read, for the user to approve (0x0225).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentSource {
    /// The project.
    pub project_id: ProjectId,
    /// Identity of the contents, named by `CaptureEnvironment`.
    pub source: WireDigest,
    /// The commit they were read from, at most 64 bytes.
    pub commit: String,
    /// Every input path, the flake files included.
    pub inputs: Vec<String>,
    /// The first files below them: at most 128 and 8 KiB.
    pub files: Vec<String>,
    /// How many files there are.
    pub files_total: u32,
    /// Names of the variables a capture may keep, at most 64.
    pub variables: Vec<String>,
}

impl Validate for EnvironmentSource {
    fn validate(&self) -> Result<(), Error> {
        text("commit", &self.commit, 1, MAX_LABEL)?;
        let all = MAX_ENVIRONMENT_INPUTS + FLAKE_FILES.len();
        let total = MAX_ENVIRONMENT_TEXT + FLAKE_FILES.concat().len();
        bounded_texts("inputs", &self.inputs, all, MAX_INPUT, total)?;
        texts("files", &self.files, MAX_ENVIRONMENT_FILES, crate::MAX_PATH)?;
        if u32::try_from(self.files.len()).map_or(true, |listed| listed > self.files_total) {
            return Err(bound("files_total", BoundReason::OutOfRange));
        }
        texts("variables", &self.variables, MAX_VARIABLES, 128)
    }
}

/// Captures exactly the inspected source, which runs the project's Nix code (0x0226).
///
/// The answer comes once the attempt is recorded; read the environment for its end.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureEnvironment {
    /// The project.
    pub project_id: ProjectId,
    /// The source the user approved.
    pub source: WireDigest,
}

/// Asks a running capture to stop (0x0227).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelEnvironmentCapture {
    /// The project.
    pub project_id: ProjectId,
}

/// Makes commands use exactly one capture (0x0228).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActivateEnvironment {
    /// The project.
    pub project_id: ProjectId,
    /// The capture.
    pub identity: WireDigest,
    /// Whether a changed source is accepted.
    pub stale: StaleSource,
}

/// Returns the project to the baseline and forgets its captures (0x0229).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClearEnvironment {
    /// The project.
    pub project_id: ProjectId,
    /// Revision precondition.
    pub expected_revision: u32,
}

/// A list of paths or names with a bound on each and on all together.
fn texts(field: &'static str, items: &[String], max: usize, entry_max: usize) -> Result<(), Error> {
    bounded_texts(field, items, max, entry_max, MAX_ENVIRONMENT_TEXT)
}

fn bounded_texts(
    field: &'static str,
    items: &[String],
    max: usize,
    entry_max: usize,
    total_max: usize,
) -> Result<(), Error> {
    count(field, items.len(), 0, max)?;
    items
        .iter()
        .try_for_each(|item| text(field, item, 1, entry_max))?;
    if items.iter().map(String::len).sum::<usize>() > total_max {
        return Err(bound(field, BoundReason::TooLong));
    }
    Ok(())
}

fn inputs(items: &[String]) -> Result<(), Error> {
    texts("inputs", items, MAX_ENVIRONMENT_INPUTS, MAX_INPUT)
}

no_bounds!(
    GetProjectEnvironment,
    StaleSource,
    InspectEnvironment,
    CaptureEnvironment,
    CancelEnvironmentCapture,
    ActivateEnvironment,
    ClearEnvironment
);

wire_body! {
    GetProjectEnvironment => GET_PROJECT_ENVIRONMENT,
    ProjectEnvironmentInfo => PROJECT_ENVIRONMENT_INFO,
    ConfigureEnvironment => CONFIGURE_ENVIRONMENT,
    InspectEnvironment => INSPECT_ENVIRONMENT,
    EnvironmentSource => ENVIRONMENT_SOURCE,
    CaptureEnvironment => CAPTURE_ENVIRONMENT,
    CancelEnvironmentCapture => CANCEL_ENVIRONMENT_CAPTURE,
    ActivateEnvironment => ACTIVATE_ENVIRONMENT,
    ClearEnvironment => CLEAR_ENVIRONMENT,
}
