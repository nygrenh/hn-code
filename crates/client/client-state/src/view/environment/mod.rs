//! A project's captured command environment as the UI sees it. Values of variables
//! never reach a client, only their names.
use crate::prelude::*;

use std::time::Duration;

use id_base::{MasterId, ProjectId};
use integrity_base::{EnvironmentIdentity, SourceIdentity};
use time_base::Timestamp;

use super::codes::{CapturePhase, EnvironmentProblem, EnvironmentStatus};
use super::session::Actor;

/// The first re-reads of a running capture come this often.
const POLL_SOON: Duration = Duration::from_secs(1);
/// Later ones come this often.
const POLL_LATER: Duration = Duration::from_secs(5);
/// How long a capture is watched closely.
const POLL_SOON_FOR: Duration = Duration::from_secs(30);

/// A project's environment after a read or a change.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectEnvironmentView {
    /// The project.
    pub project: Q<ProjectId>,
    /// Whether commands can use the active environment.
    pub status: EnvironmentStatus,
    /// The stored state; `None` when nothing is configured.
    pub state: Option<EnvironmentStateView>,
}

/// The stored state of a project's environment.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EnvironmentStateView {
    /// Revision for configure and clear preconditions.
    pub revision: u32,
    /// Dev shell of the next capture.
    pub shell: String,
    /// Declared inputs of the next capture, without the flake files.
    pub inputs: Vec<String>,
    /// The newest capture; not in use until it is activated.
    pub captured: Option<CapturedEnvironmentView>,
    /// What commands use; `None` is the baseline.
    pub active: Option<ActiveEnvironmentView>,
    /// The current or last capture attempt.
    pub capture: CaptureStateView,
    /// Last change.
    pub updated_at: Timestamp,
}

/// One capture.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CapturedEnvironmentView {
    /// What a command gets.
    pub identity: EnvironmentIdentity,
    /// The source it was built from.
    pub source: SourceIdentity,
    /// The dev shell it was built from.
    pub shell: String,
    /// The declared inputs it was built from, without the flake files.
    pub inputs: Vec<String>,
    /// The commit the source was read from.
    pub commit: String,
    /// The system it was built for.
    pub system: String,
    /// Names of its variables.
    pub variables: Vec<String>,
    /// Capture time.
    pub captured_at: Timestamp,
}

/// The capture commands use.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActiveEnvironmentView {
    /// The capture.
    pub captured: CapturedEnvironmentView,
    /// Whether a changed source was accepted.
    pub stale: StaleSource,
    /// Activation time.
    pub activated_at: Timestamp,
    /// Who activated it.
    pub activated_by: Actor,
}

/// Whether a changed source refuses commands.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum StaleSource {
    /// Commands need an unchanged source.
    Refuse,
    /// The user accepted this exact capture although its source changed.
    Accept,
}

/// A capture attempt.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CaptureStateView {
    /// None since the last success.
    Idle,
    /// One runs.
    Running {
        /// The approved source.
        source: SourceIdentity,
        /// Start time.
        at: Timestamp,
        /// Who approved it.
        by: Actor,
    },
    /// The last one failed.
    Failed {
        /// Why.
        problem: EnvironmentProblem,
        /// One line without secrets.
        message: String,
        /// End time.
        at: Timestamp,
    },
}

/// What a capture would read, for the user to approve.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EnvironmentSourceView {
    /// The project.
    pub project: Q<ProjectId>,
    /// Identity of the contents; a capture names it.
    pub source: SourceIdentity,
    /// The commit they were read from.
    pub commit: String,
    /// Every input path, the flake files included.
    pub inputs: Vec<String>,
    /// The first files below them.
    pub files: Vec<String>,
    /// How many files there are.
    pub files_total: u32,
    /// Names of the variables a capture may keep.
    pub variables: Vec<String>,
}

/// Whether the project still has the source of the active environment.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SourceState {
    /// Not known: not inspected, or the inspection read other inputs or failed.
    Unknown,
    /// Unchanged.
    Current,
    /// Changed; commands are refused unless that was accepted.
    Changed,
}

/// The environment as project listings carry it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EnvironmentSummaryView {
    /// Changes with every change of the environment.
    pub revision: u32,
    /// The newest capture.
    pub captured: Option<EnvironmentIdentity>,
    /// What commands use; `None` is the baseline.
    pub active: Option<EnvironmentIdentity>,
    /// The capture attempt.
    pub capture: CapturePhase,
}

/// A change of a project's environment. Repeating one that took effect changes nothing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EnvironmentChange {
    /// Sets what the next capture reads; the active environment stays.
    Configure {
        /// Revision precondition; `None` for a first configuration.
        expected_revision: Option<u32>,
        /// Dev shell name.
        shell: String,
        /// Declared input paths relative to the project folder.
        inputs: Vec<String>,
    },
    /// Captures exactly the inspected source, which runs the project's Nix code.
    Capture {
        /// The source the user approved.
        source: SourceIdentity,
    },
    /// Asks a running capture to stop.
    CancelCapture,
    /// Makes commands use exactly one capture.
    Activate {
        /// The capture the user approved.
        identity: EnvironmentIdentity,
        /// Whether a changed source is accepted.
        stale: StaleSource,
    },
    /// Returns the project to the baseline and forgets its captures.
    Clear {
        /// Revision precondition.
        expected_revision: u32,
    },
}

impl ProjectEnvironmentView {
    /// What commands use; `None` is the baseline.
    pub fn active(&self) -> Option<&ActiveEnvironmentView> {
        self.state.as_ref()?.active.as_ref()
    }

    /// The newest capture when commands do not use it yet.
    pub fn waiting(&self) -> Option<&CapturedEnvironmentView> {
        let captured = self.state.as_ref()?.captured.as_ref()?;
        (self.active().map(|active| active.captured.identity) != Some(captured.identity))
            .then_some(captured)
    }

    /// The capture an activation can name, when `identity` is one.
    pub fn capture_of(&self, identity: EnvironmentIdentity) -> Option<&CapturedEnvironmentView> {
        let state = self.state.as_ref()?;
        state
            .captured
            .iter()
            .chain(state.active.as_ref().map(|active| &active.captured))
            .find(|captured| captured.identity == identity)
    }

    /// What an inspection says about the source of the active environment. It reads the
    /// inputs of the next capture, so it says nothing when those are others.
    pub fn source_state(
        &self,
        inspected: Result<&EnvironmentSourceView, EnvironmentProblem>,
    ) -> SourceState {
        let Some((state, active)) = self.state.as_ref().zip(self.active()) else {
            return SourceState::Unknown;
        };
        if state.inputs != active.captured.inputs {
            return SourceState::Unknown;
        }
        match inspected {
            Ok(found) if found.source == active.captured.source => SourceState::Current,
            Ok(_) | Err(EnvironmentProblem::DirtySource) => SourceState::Changed,
            Err(_) => SourceState::Unknown,
        }
    }

    /// Whether a capture runs.
    pub const fn capture_running(&self) -> bool {
        matches!(
            &self.state,
            Some(EnvironmentStateView {
                capture: CaptureStateView::Running { .. },
                ..
            })
        )
    }

    /// How long to wait before reading again, `watched` after the capture was first
    /// seen running; `None` when nothing runs. The master does not announce an end.
    pub fn next_read(&self, watched: Duration) -> Option<Duration> {
        self.capture_running()
            .then_some(if watched < POLL_SOON_FOR {
                POLL_SOON
            } else {
                POLL_LATER
            })
    }
}

impl EnvironmentSourceView {
    /// Files the listing leaves out.
    pub fn files_omitted(&self) -> u32 {
        self.files_total
            .saturating_sub(u32::try_from(self.files.len()).unwrap_or(u32::MAX))
    }
}
