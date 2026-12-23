//! A project's captured command environment: configuration, capture and activation.
use crate::prelude::*;

use integrity_base::{EnvironmentIdentity, SourceIdentity};

use crate::{Precondition, Revision, macros::reject_nul};

/// Most input paths a configuration declares, the flake files not counted.
pub const MAX_ENVIRONMENT_INPUTS: usize = 32;
/// Most bytes of all declared input paths together.
pub const MAX_ENVIRONMENT_INPUT_BYTES: usize = 8 * 1024;
/// Most variable names a capture records.
pub const MAX_ENVIRONMENT_VARIABLES: usize = 64;

text_newtype!(
    /// The name of a dev shell.
    ShellName,
    "environment_shell",
    1,
    64,
    check_name
);
text_newtype!(
    /// A declared input path, relative to the project folder.
    EnvironmentInput,
    "environment_input",
    1,
    1024,
    check_input
);
text_newtype!(
    /// The name of a captured variable; values are never stored here.
    VariableName,
    "environment_variable",
    1,
    128,
    check_name
);
text_newtype!(
    /// A commit or system name of a capture, for display.
    EnvironmentLabel,
    "environment_label",
    1,
    64,
    check_line
);
text_newtype!(
    /// Why a capture failed, without credentials.
    EnvironmentMessage,
    "environment_message",
    1,
    512,
    check_text
);

/// Which dev shell to capture and which files it may read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EnvironmentConfig {
    shell: ShellName,
    inputs: Vec<EnvironmentInput>,
}

impl EnvironmentConfig {
    /// Sorts `inputs` and drops repeats. The flake files always belong to the input
    /// set and need not be named.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Invalid`] on `environment_inputs` for more than
    /// [`MAX_ENVIRONMENT_INPUTS`] paths or [`MAX_ENVIRONMENT_INPUT_BYTES`].
    pub fn new(shell: ShellName, mut inputs: Vec<EnvironmentInput>) -> Result<Self, Error> {
        inputs.sort_unstable();
        inputs.dedup();
        let bytes: usize = inputs.iter().map(|path| path.as_str().len()).sum();
        if inputs.len() > MAX_ENVIRONMENT_INPUTS || bytes > MAX_ENVIRONMENT_INPUT_BYTES {
            return Err(catalog_err!(
                Invalid {
                    field: "environment_inputs"
                },
                "too many environment inputs"
            ));
        }
        Ok(Self { shell, inputs })
    }

    /// Returns the dev shell.
    #[must_use]
    pub const fn shell(&self) -> &ShellName {
        &self.shell
    }

    /// Returns the declared paths, sorted.
    #[must_use]
    pub fn inputs(&self) -> &[EnvironmentInput] {
        &self.inputs
    }
}

/// The last successful capture.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CapturedFacts {
    /// What a command would get.
    pub identity: EnvironmentIdentity,
    /// The source it was built from.
    pub source: SourceIdentity,
    /// The configuration it was built with.
    pub config: EnvironmentConfig,
    /// The commit the source was read from.
    pub commit: EnvironmentLabel,
    /// The system it was built for.
    pub system: EnvironmentLabel,
    /// Names of its variables.
    pub variables: Vec<VariableName>,
    /// When it was captured.
    pub at: Timestamp,
}

/// Whether a changed source refuses commands.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum StalePolicy {
    /// Commands need an unchanged source.
    Refuse,
    /// The user accepted this exact identity although its source changed.
    Accept,
}

/// The environment `run_command` uses.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActiveEnvironment {
    /// The activated capture.
    pub facts: CapturedFacts,
    /// Whether a changed source is accepted.
    pub stale: StalePolicy,
    /// When it was activated.
    pub at: Timestamp,
    /// Who activated it.
    pub by: Actor,
}

named_enum! {
    /// Why a capture failed.
    CaptureFailure, "capture_failure" {
        /// The configuration is malformed.
        InvalidRequest => "invalid_request",
        /// Nix is not installed or does not answer.
        Unavailable => "unavailable",
        /// This platform has no captured environments.
        UnsupportedPlatform => "unsupported_platform",
        /// The installed Nix is not a supported version.
        UnsupportedVersion => "unsupported_version",
        /// A declared file differs from the current commit.
        DirtySource => "dirty_source",
        /// An input cannot be bound to the commit.
        UnpinnedSource => "unpinned_source",
        /// The source is not the approved one.
        SourceChanged => "source_changed",
        /// A size or count limit was passed.
        TooLarge => "too_large",
        /// Nix reported an error.
        Evaluation => "evaluation",
        /// A variable looks like it holds a credential.
        Secret => "secret",
        /// The deadline passed.
        TimedOut => "timed_out",
        /// The user cancelled it.
        Cancelled => "cancelled",
        /// The master stopped while it ran.
        Interrupted => "interrupted",
        /// Anything else.
        Internal => "internal",
    }
}

/// The current or last capture attempt.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CaptureState {
    /// None since the last success.
    Idle,
    /// One runs; committed before the project's code does.
    Running {
        /// The approved source.
        source: SourceIdentity,
        /// When it started.
        at: Timestamp,
        /// Who approved it.
        by: Actor,
    },
    /// The last one failed.
    Failed {
        /// Why.
        failure: CaptureFailure,
        /// One safe line about it.
        message: EnvironmentMessage,
        /// When it ended.
        at: Timestamp,
    },
}

/// The environment of one project. Its absence means the baseline environment.
///
/// Every transition checks its preconditions and takes the next revision; an error
/// changes nothing. The store replaces the row under the revision it was read with.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectEnvironment {
    /// The project.
    pub project_id: ProjectId,
    /// Optimistic-concurrency revision.
    pub revision: Revision,
    /// What the next capture uses.
    pub config: EnvironmentConfig,
    /// The newest capture, not in use until it is activated.
    pub captured: Option<CapturedFacts>,
    /// What commands use; `None` is the baseline.
    pub active: Option<ActiveEnvironment>,
    /// The capture attempt.
    pub capture: CaptureState,
    /// When it last changed.
    pub updated_at: Timestamp,
}

impl ProjectEnvironment {
    /// Starts a configuration with nothing captured.
    #[must_use]
    pub const fn new(project_id: ProjectId, config: EnvironmentConfig, at: Timestamp) -> Self {
        Self {
            project_id,
            revision: Revision::MIN,
            config,
            captured: None,
            active: None,
            capture: CaptureState::Idle,
            updated_at: at,
        }
    }

    /// Replaces what the next capture uses; the active environment stays.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::PreconditionFailed`] with [`Precondition::CaptureRunning`].
    pub fn configure(&mut self, config: EnvironmentConfig, at: Timestamp) -> Result<(), Error> {
        self.ensure_no_capture()?;
        self.advance(at)?;
        self.config = config;
        Ok(())
    }

    /// Records an approved capture of `source` before it runs.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::PreconditionFailed`] with [`Precondition::CaptureRunning`].
    pub fn begin_capture(
        &mut self,
        source: SourceIdentity,
        by: Actor,
        at: Timestamp,
    ) -> Result<(), Error> {
        self.ensure_no_capture()?;
        self.advance(at)?;
        self.capture = CaptureState::Running { source, at, by };
        Ok(())
    }

    /// Records a finished capture. It is not activated.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Conflict`] on `capture` when no capture of that source runs.
    pub fn finish_capture(&mut self, facts: CapturedFacts) -> Result<(), Error> {
        match self.capture {
            CaptureState::Running { source, .. } if source == facts.source => {}
            _ => return Err(not_running()),
        }
        self.advance(facts.at)?;
        self.captured = Some(facts);
        self.capture = CaptureState::Idle;
        Ok(())
    }

    /// Records that the running capture failed; earlier captures stay usable.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Conflict`] on `capture` when none runs.
    pub fn fail_capture(
        &mut self,
        failure: CaptureFailure,
        message: EnvironmentMessage,
        at: Timestamp,
    ) -> Result<(), Error> {
        if !matches!(self.capture, CaptureState::Running { .. }) {
            return Err(not_running());
        }
        self.advance(at)?;
        self.capture = CaptureState::Failed {
            failure,
            message,
            at,
        };
        Ok(())
    }

    /// Makes commands use exactly `identity`: the newest capture or the active one.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Conflict`] on `identity` when neither has it.
    pub fn activate(
        &mut self,
        identity: EnvironmentIdentity,
        stale: StalePolicy,
        by: Actor,
        at: Timestamp,
    ) -> Result<(), Error> {
        let facts = self
            .captured
            .iter()
            .chain(self.active.iter().map(|active| &active.facts))
            .find(|facts| facts.identity == identity)
            .cloned()
            .ok_or_else(|| {
                catalog_err!(
                    Conflict {
                        entity: CatalogEntity::Environment,
                        field: "identity"
                    },
                    "no capture of the project has this identity"
                )
            })?;
        self.advance(at)?;
        self.active = Some(ActiveEnvironment {
            facts,
            stale,
            at,
            by,
        });
        Ok(())
    }

    /// Takes a new revision without another change, so that writes which expect the old
    /// one fail.
    ///
    /// # Errors
    ///
    /// The error of an exhausted [`Revision`].
    pub fn renew(&mut self, at: Timestamp) -> Result<(), Error> {
        self.advance(at)
    }

    /// Returns the identities that must stay kept.
    pub fn identities(&self) -> impl Iterator<Item = EnvironmentIdentity> {
        self.captured
            .iter()
            .chain(self.active.iter().map(|active| &active.facts))
            .map(|facts| facts.identity)
    }

    /// Returns the short form that project lists show.
    #[must_use]
    pub fn summary(&self) -> EnvironmentSummary {
        EnvironmentSummary {
            revision: self.revision,
            captured: self.captured.as_ref().map(|facts| facts.identity),
            active: self.active.as_ref().map(|active| active.facts.identity),
            capture: match self.capture {
                CaptureState::Idle => CapturePhase::Idle,
                CaptureState::Running { .. } => CapturePhase::Running,
                CaptureState::Failed { .. } => CapturePhase::Failed,
            },
        }
    }

    fn ensure_no_capture(&self) -> Result<(), Error> {
        if matches!(self.capture, CaptureState::Running { .. }) {
            return Err(catalog_err!(
                PreconditionFailed {
                    reason: Precondition::CaptureRunning
                },
                "an environment capture is running"
            ));
        }
        Ok(())
    }

    fn advance(&mut self, at: Timestamp) -> Result<(), Error> {
        self.revision = self.revision.next()?;
        self.updated_at = at;
        Ok(())
    }
}

named_enum! {
    /// The phase of a [`CaptureState`].
    CapturePhase, "capture_phase" {
        /// None since the last success.
        Idle => "idle",
        /// One runs.
        Running => "running",
        /// The last one failed.
        Failed => "failed",
    }
}

/// What a project list shows of an environment.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EnvironmentSummary {
    /// Changes with every change of the environment.
    pub revision: Revision,
    /// The newest capture.
    pub captured: Option<EnvironmentIdentity>,
    /// What commands use.
    pub active: Option<EnvironmentIdentity>,
    /// The capture attempt.
    pub capture: CapturePhase,
}

fn not_running() -> Error {
    catalog_err!(
        Conflict {
            entity: CatalogEntity::Environment,
            field: "capture"
        },
        "no such capture is running"
    )
}

fn check_name(value: &str) -> Result<(), Error> {
    let plain = value.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    plain.then_some(()).ok_or_else(|| {
        catalog_err!(
            Invalid {
                field: "environment_name"
            },
            "name has other characters than letters, digits, `_` and `-`"
        )
    })
}

fn check_input(value: &str) -> Result<(), Error> {
    check_line(value)?;
    let plain =
        !value.contains('\\') && !value.split('/').any(|part| matches!(part, "" | "." | ".."));
    plain.then_some(()).ok_or_else(|| {
        catalog_err!(
            Invalid {
                field: "environment_input"
            },
            "input path must be relative, without `.` or `..`"
        )
    })
}

fn check_line(value: &str) -> Result<(), Error> {
    if value.chars().any(char::is_control) {
        return Err(catalog_err!(
            Invalid {
                field: "environment_text"
            },
            "text has control characters"
        ));
    }
    Ok(())
}

fn check_text(value: &str) -> Result<(), Error> {
    reject_nul(value, "environment_message")
}
