//! Captured project environments: the store port and what one command gets.
use crate::prelude::*;

use std::{fmt, path::PathBuf, sync::Arc, time::Instant};

use base::BoxFuture;
use integrity_base::{EnvironmentIdentity, SourceIdentity};

/// Answers whether an environment is still the one its project uses. Must not block.
pub type LaunchCheck = Arc<dyn Fn() -> bool + Send + Sync>;

/// Why an operation on captured environments failed.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum EnvironmentProblem {
    /// The configuration is malformed.
    InvalidRequest,
    /// The tool that captures is not installed or does not answer.
    Unavailable,
    /// This platform has no captured environments.
    UnsupportedPlatform,
    /// The installed tool is not a supported version.
    UnsupportedVersion,
    /// A declared file differs from the current commit.
    DirtySource,
    /// An input cannot be bound to a commit.
    UnpinnedSource,
    /// The source is not the one that was named.
    SourceChanged,
    /// A size or count limit was passed.
    TooLarge,
    /// The project's environment code failed.
    Evaluation,
    /// The tool answered something unexpected.
    InvalidOutput,
    /// A variable looks like it holds a credential.
    Secret,
    /// The deadline passed.
    TimedOut,
    /// The caller cancelled.
    Cancelled,
    /// A process may still run.
    Cleanup,
    /// The environment is still in use.
    InUse,
    /// No such environment is kept.
    NotFound,
    /// Files could not be used.
    Io,
}

/// Which environment of which folder to capture.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EnvironmentSpec {
    /// Absolute project folder.
    pub root: PathBuf,
    /// Name of the dev shell.
    pub shell: String,
    /// Declared input paths besides the flake files, relative to `root`.
    pub inputs: Vec<String>,
}

/// What a capture would read, for the user to approve.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceReport {
    /// Identity of the contents.
    pub identity: SourceIdentity,
    /// The commit they were read from.
    pub commit: String,
    /// Every declared input path, the flake files included.
    pub inputs: Vec<String>,
    /// Every file below them, sorted.
    pub files: Vec<String>,
    /// Names of the variables a capture may keep.
    pub variables: Vec<String>,
}

/// How the declared inputs compare with a captured source.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EnvironmentFreshness {
    /// They are the captured ones.
    Unchanged,
    /// They differ.
    Changed {
        /// What changed, in one line without file contents.
        reason: String,
    },
}

/// Bounds of one store operation.
#[derive(Clone, Debug)]
pub struct EnvironmentControl {
    /// Ends the operation early.
    pub cancellation: CancellationToken,
    /// When it must end.
    pub deadline: Instant,
}

/// An immutable captured environment. Holding it prevents its release.
pub trait KeptEnvironment: fmt::Debug + Send + Sync {
    /// Returns its identity.
    fn identity(&self) -> EnvironmentIdentity;
    /// Returns the identity of the source it was built from.
    fn source(&self) -> SourceIdentity;
    /// Returns the commit the source was read from.
    fn commit(&self) -> &str;
    /// Returns the name of the system it was built for.
    fn system(&self) -> &str;
    /// Returns the names of its variables, sorted. Values are never shown.
    fn variables(&self) -> Vec<String>;
    /// Returns the environment of a command.
    ///
    /// # Errors
    /// [`ErrorKind::Environment`] if a variable cannot be passed to a command.
    fn environment(&self) -> Result<Environment, Error>;
}

/// Captures environments and keeps them over restarts. Open and object-safe.
///
/// Every method but [`Self::get`] and [`Self::identities`] may run processes or file
/// access, off the executor's workers. Errors are [`ErrorKind::Environment`]; their
/// text never holds a variable's value or a credential. `control` bounds the operation;
/// a dropped future leaves its processes to the adapter's reaper.
pub trait EnvironmentStore: fmt::Debug + Send + Sync {
    /// Reads the declared inputs. The project's code does not run.
    ///
    /// # Errors
    /// When the inputs cannot be bound to the current commit. Nothing changes.
    fn inspect<'a>(
        &'a self,
        spec: &'a EnvironmentSpec,
        control: EnvironmentControl,
    ) -> BoxFuture<'a, Result<SourceReport, Error>>;

    /// Builds and keeps the environment of exactly `source`. Runs the project's code.
    ///
    /// # Errors
    /// [`EnvironmentProblem::SourceChanged`] when the inputs are not `source` any more,
    /// before anything runs. Nothing is kept after an error.
    fn capture<'a>(
        &'a self,
        spec: &'a EnvironmentSpec,
        source: SourceIdentity,
        control: EnvironmentControl,
    ) -> BoxFuture<'a, Result<Arc<dyn KeptEnvironment>, Error>>;

    /// Compares the inputs with `source` now. The project's code does not run.
    ///
    /// # Errors
    /// When they cannot be compared; freshness is then unknown.
    fn probe<'a>(
        &'a self,
        spec: &'a EnvironmentSpec,
        source: SourceIdentity,
        control: EnvironmentControl,
    ) -> BoxFuture<'a, Result<EnvironmentFreshness, Error>>;

    /// Returns a kept environment.
    fn get(&self, identity: EnvironmentIdentity) -> Option<Arc<dyn KeptEnvironment>>;

    /// Returns the identity of every kept environment.
    fn identities(&self) -> Vec<EnvironmentIdentity>;

    /// Stops keeping an environment.
    ///
    /// # Errors
    /// [`EnvironmentProblem::InUse`] while anyone holds it, which changes nothing;
    /// [`EnvironmentProblem::NotFound`]; [`EnvironmentProblem::Io`].
    fn release(&self, identity: EnvironmentIdentity) -> BoxFuture<'_, Result<(), Error>>;
}

/// Keeps nothing and refuses to capture.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoEnvironments;

impl NoEnvironments {
    fn refuse<T: Send + 'static>() -> BoxFuture<'static, Result<T, Error>> {
        Box::pin(async {
            Err(exec_err!(
                Environment {
                    problem: EnvironmentProblem::Unavailable
                },
                "captured environments are not available"
            ))
        })
    }
}

impl EnvironmentStore for NoEnvironments {
    fn inspect<'a>(
        &'a self,
        _spec: &'a EnvironmentSpec,
        _control: EnvironmentControl,
    ) -> BoxFuture<'a, Result<SourceReport, Error>> {
        Self::refuse()
    }

    fn capture<'a>(
        &'a self,
        _spec: &'a EnvironmentSpec,
        _source: SourceIdentity,
        _control: EnvironmentControl,
    ) -> BoxFuture<'a, Result<Arc<dyn KeptEnvironment>, Error>> {
        Self::refuse()
    }

    fn probe<'a>(
        &'a self,
        _spec: &'a EnvironmentSpec,
        _source: SourceIdentity,
        _control: EnvironmentControl,
    ) -> BoxFuture<'a, Result<EnvironmentFreshness, Error>> {
        Self::refuse()
    }

    fn get(&self, _identity: EnvironmentIdentity) -> Option<Arc<dyn KeptEnvironment>> {
        None
    }

    fn identities(&self) -> Vec<EnvironmentIdentity> {
        Vec::new()
    }

    fn release(&self, _identity: EnvironmentIdentity) -> BoxFuture<'_, Result<(), Error>> {
        Self::refuse()
    }
}

/// The environment one call was admitted with. Clones hold the same environment.
#[derive(Clone)]
pub struct CommandEnvironment {
    kept: Option<Arc<dyn KeptEnvironment>>,
    environment: Environment,
    active: LaunchCheck,
}

impl CommandEnvironment {
    /// Uses [`Environment::standard`] while `active` answers true.
    pub fn baseline(active: LaunchCheck) -> Self {
        Self {
            kept: None,
            environment: Environment::standard(),
            active,
        }
    }

    /// Uses a captured environment while `active` answers true, and holds it.
    ///
    /// # Errors
    /// Those of [`KeptEnvironment::environment`].
    ///
    /// # Panics
    /// Never.
    pub fn captured(kept: Arc<dyn KeptEnvironment>, active: LaunchCheck) -> Result<Self, Error> {
        Ok(Self {
            environment: kept.environment()?,
            kept: Some(kept),
            active,
        })
    }

    /// Returns the captured identity; `None` is the baseline.
    pub fn identity(&self) -> Option<EnvironmentIdentity> {
        self.kept.as_ref().map(|kept| kept.identity())
    }

    /// Returns what a command gets.
    pub const fn environment(&self) -> &Environment {
        &self.environment
    }

    /// Returns whether the project still uses this environment.
    pub fn is_active(&self) -> bool {
        (self.active)()
    }

    /// Returns the check for [`ExecutionIo::with_launch_check`].
    pub fn launch_check(&self) -> LaunchCheck {
        Arc::clone(&self.active)
    }
}

impl Default for CommandEnvironment {
    /// The baseline, always active.
    fn default() -> Self {
        Self::baseline(Arc::new(|| true))
    }
}

impl fmt::Debug for CommandEnvironment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CommandEnvironment")
            .field("identity", &self.identity())
            .field("active", &self.is_active())
            .finish_non_exhaustive()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<CommandEnvironment>();
    assert_send_sync::<dyn EnvironmentStore>();
};
