//! Capturing, keeping and releasing environments.
use crate::prelude::*;

use std::{
    collections::BTreeMap,
    ffi::OsString,
    fmt, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use integrity_base::{EnvironmentIdentity, SourceIdentity};
use process_tree_base::TreeReaper;

use crate::{
    captured::{CapturedEnvironment, Facts},
    nix::{self, Nix},
    process::Control,
    source::{Git, InputSet, SourceSnapshot},
    variables::{self, VariableAllowlist},
};
use disk::Disk;

mod disk;

const MAX_SHELL_NAME: usize = 64;

/// Which dev shell of which folder to capture, and what to keep of it.
#[derive(Clone, Debug)]
pub struct ShellRequest {
    root: PathBuf,
    shell: String,
    inputs: InputSet,
    variables: VariableAllowlist,
}

impl ShellRequest {
    /// Asks for `devShells.<this system>.<shell>` of the flake in `root`.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidRequest`] for a relative `root` or a shell name with other
    /// characters than letters, digits, `_` and `-`. No I/O.
    ///
    /// # Panics
    /// Never.
    pub fn new(
        root: impl Into<PathBuf>,
        shell: impl Into<String>,
        inputs: InputSet,
        variables: VariableAllowlist,
    ) -> Result<Self, Error> {
        let (root, shell) = (root.into(), shell.into());
        if !root.is_absolute() {
            return Err(env_nix_err!(
                InvalidRequest,
                "the project folder must be an absolute path"
            ));
        }
        let named = !shell.is_empty()
            && shell.len() <= MAX_SHELL_NAME
            && shell.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && shell
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !named {
            return Err(env_nix_err!(
                InvalidRequest,
                "the dev shell name is invalid"
            ));
        }
        Ok(Self {
            root,
            shell,
            inputs,
            variables,
        })
    }

    /// Returns the declared inputs.
    pub const fn inputs(&self) -> &InputSet {
        &self.inputs
    }

    /// Returns the variables that may be kept.
    pub const fn variables(&self) -> &VariableAllowlist {
        &self.variables
    }
}

/// How the declared inputs compare with a captured source.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Freshness {
    /// The current commit and the folder have exactly the captured inputs.
    Unchanged,
    /// The current commit has other inputs, or the folder has uncommitted changes to them.
    Changed {
        /// What changed, in one line.
        reason: String,
    },
}

/// Where the programs are and where environments are kept.
#[derive(Clone, Debug)]
pub struct NixEnvironmentsConfig {
    /// The Nix program, normally of [`crate::locate_nix`]; `None` when there is none.
    pub nix: Option<PathBuf>,
    /// The git program.
    pub git: OsString,
    /// A directory of its own, created for this user only.
    pub directory: PathBuf,
    /// Takes over processes of dropped operations; its worker must run.
    pub reaper: TreeReaper,
}

/// Captures dev shell environments and keeps them, over restarts, until they are released.
///
/// One value owns its directory: two on the same directory delete each other's work.
pub struct NixEnvironments {
    config: NixEnvironmentsConfig,
    disk: Disk,
    kept: Mutex<BTreeMap<EnvironmentIdentity, Arc<CapturedEnvironment>>>,
    /// Captures share the staging directory, so they take turns.
    capturing: tokio::sync::Mutex<()>,
}

impl NixEnvironments {
    /// Opens the directory and loads what it keeps. Nix does not run.
    ///
    /// Leftovers of interrupted captures and entries that are damaged or whose store
    /// path is gone are deleted.
    ///
    /// # Errors
    /// [`ErrorKind::Io`] if the directory cannot be used.
    ///
    /// # Panics
    /// Outside a Tokio runtime. File access runs on its blocking pool; dropping the
    /// future lets a started pass over the directory end by itself.
    pub async fn open(config: NixEnvironmentsConfig) -> Result<Self, Error> {
        let disk = Disk::new(config.directory.clone());
        let opening = disk.clone();
        let kept = blocking(move || opening.open()).await?;
        Ok(Self {
            config,
            disk,
            kept: Mutex::new(
                kept.into_iter()
                    .map(|environment| (environment.identity, Arc::new(environment)))
                    .collect(),
            ),
            capturing: tokio::sync::Mutex::new(()),
        })
    }

    /// Reads the declared inputs from the current commit. Nix does not run.
    ///
    /// # Errors
    /// [`ErrorKind::UnsupportedPlatform`]; [`ErrorKind::DirtySource`] when a declared
    /// file differs from the commit or is not committed; [`ErrorKind::UnpinnedSource`]
    /// without a commit, for a missing path, a link, a submodule or a local or unlocked
    /// flake input; [`ErrorKind::TooLarge`]; [`ErrorKind::TimedOut`],
    /// [`ErrorKind::Cancelled`], [`ErrorKind::Cleanup`], [`ErrorKind::Unavailable`]
    /// without git, and [`ErrorKind::Io`]. Nothing is changed.
    ///
    /// # Panics
    /// Outside a Tokio runtime.
    ///
    /// `control` bounds it. Cancelled or dropped, its processes are stopped; a dropped
    /// one leaves that to the reaper.
    pub async fn inspect(
        &self,
        request: &ShellRequest,
        control: &Control,
    ) -> Result<SourceSnapshot, Error> {
        nix::system()?;
        let snapshot = self.snapshot(request, control).await?;
        let root = request.root.clone();
        let (snapshot, changed) = blocking(move || {
            let changed = snapshot.differs_from(&root)?.map(str::to_owned);
            Ok((snapshot, changed))
        })
        .await?;
        match changed {
            None => Ok(snapshot),
            Some(path) => Err(env_nix_err!(
                DirtySource,
                format!("`{path}` differs from the current commit")
            )),
        }
    }

    /// Evaluates and builds the dev shell from `snapshot` and keeps the result.
    ///
    /// This runs the project's Nix code, so the caller must have the user's approval of
    /// exactly this snapshot. Evaluation is pure; builds run in the sandbox the system's
    /// Nix is configured with, and may download. Captures run one at a time. An equal
    /// environment that is already kept is returned instead of a second one.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidRequest`] if `snapshot` was read for other inputs;
    /// [`ErrorKind::Unavailable`], [`ErrorKind::UnsupportedPlatform`] and
    /// [`ErrorKind::UnsupportedVersion`]; [`ErrorKind::Evaluation`] with Nix's redacted
    /// last error; [`ErrorKind::UnpinnedSource`] for a stale lock file or a variable that
    /// names an unprotected store path; [`ErrorKind::Secret`], [`ErrorKind::TooLarge`],
    /// [`ErrorKind::InvalidOutput`], [`ErrorKind::TimedOut`], [`ErrorKind::Cancelled`],
    /// [`ErrorKind::Cleanup`] and [`ErrorKind::Io`]. Nothing is kept after an error, but
    /// store paths Nix already made stay until its next garbage collection.
    ///
    /// # Panics
    /// Outside a Tokio runtime.
    ///
    /// `control` bounds it, the wait for other captures included. Dropped, it leaves its
    /// processes to the reaper and its files to the next capture or
    /// [`NixEnvironments::open`].
    pub async fn capture(
        &self,
        request: &ShellRequest,
        snapshot: Arc<SourceSnapshot>,
        control: &Control,
    ) -> Result<Arc<CapturedEnvironment>, Error> {
        let system = nix::system()?;
        if snapshot.inputs() != &request.inputs {
            return Err(env_nix_err!(
                InvalidRequest,
                "the snapshot was read for other inputs"
            ));
        }
        let program = self
            .config
            .nix
            .as_deref()
            .ok_or_else(|| env_nix_err!(Unavailable, "nix is not installed"))?;
        let _turn = control.bound(self.capturing.lock()).await?;
        let nix = Nix {
            program,
            home: &self.disk.home(),
            reaper: &self.config.reaper,
            control,
        };
        nix.check_version().await?;
        let (disk, files) = (self.disk.clone(), Arc::clone(&snapshot));
        let staged = blocking(move || disk.stage(&files)).await?;
        let source = nix.add_source(&staged).await;
        let disk = self.disk.clone();
        blocking(move || disk.clear_staging()).await?;
        let source = source?;
        let disk = self.disk.clone();
        let directory = blocking(move || disk.reserve()).await?;
        let built = self
            .build(&nix, &source, system, request, &snapshot, &directory)
            .await;
        let kept = match built {
            Ok(environment) => self.keep(environment).await,
            Err(error) => Err(error),
        };
        // Also reached for an equal environment, whose second root is not needed.
        if !matches!(&kept, Ok(kept) if kept.directory == directory) {
            let disk = self.disk.clone();
            blocking(move || disk.remove(&directory)).await?;
        }
        kept
    }

    async fn build(
        &self,
        nix: &Nix<'_>,
        source: &str,
        system: &str,
        request: &ShellRequest,
        snapshot: &SourceSnapshot,
        directory: &Path,
    ) -> Result<CapturedEnvironment, Error> {
        let printed = nix
            .print_shell(source, system, &request.shell, &Disk::root_link(directory))
            .await?;
        let variables = variables::filter(&printed, &request.variables)?;
        let owned = directory.to_owned();
        let rooted = blocking(move || Disk::rooted(&owned)).await?;
        variables::check_rooted(&variables, &nix.closure(&rooted).await?)?;
        let facts = Facts {
            source: snapshot.identity(),
            revision: snapshot.revision().to_owned(),
            system: system.to_owned(),
            shell: request.shell.clone(),
            variables,
        };
        Ok(CapturedEnvironment {
            identity: facts.identity(),
            facts,
            directory: directory.to_owned(),
        })
    }

    async fn keep(
        &self,
        environment: CapturedEnvironment,
    ) -> Result<Arc<CapturedEnvironment>, Error> {
        if let Some(kept) = self.get(environment.identity) {
            return Ok(kept);
        }
        let environment = Arc::new(environment);
        let writing = Arc::clone(&environment);
        blocking(move || Disk::save(&writing)).await?;
        self.kept()
            .insert(environment.identity, Arc::clone(&environment));
        Ok(environment)
    }

    /// Compares the inputs `request` declares now with `source`. Nix does not run.
    ///
    /// It detects changed, added, deleted and uncommitted files among the declared
    /// inputs, whether or not `flake.lock` changed. It cannot see that an undeclared
    /// file now exists that the evaluation once looked for and missed, or that Nix or
    /// its system configuration changed. The answer holds for the moment it is given.
    ///
    /// # Errors
    /// [`ErrorKind::UnpinnedSource`] when the folder can no longer be compared, for
    /// example without a commit; otherwise as [`Self::inspect`]. Freshness is unknown
    /// after an error and must not be assumed.
    ///
    /// # Panics
    /// Outside a Tokio runtime.
    ///
    /// Bounded, cancelled and dropped as [`Self::inspect`].
    pub async fn probe(
        &self,
        request: &ShellRequest,
        source: SourceIdentity,
        control: &Control,
    ) -> Result<Freshness, Error> {
        match self.inspect(request, control).await {
            Ok(snapshot) if snapshot.identity() == source => Ok(Freshness::Unchanged),
            Ok(_) => Ok(Freshness::Changed {
                reason: "the current commit has other inputs".to_owned(),
            }),
            Err(error) if error.kind() == ErrorKind::DirtySource => Ok(Freshness::Changed {
                reason: error.to_string(),
            }),
            Err(error) => Err(error),
        }
    }

    /// Returns a kept environment. Holding it prevents its release.
    pub fn get(&self, identity: EnvironmentIdentity) -> Option<Arc<CapturedEnvironment>> {
        self.kept().get(&identity).cloned()
    }

    /// Returns the identity of every kept environment, sorted.
    pub fn identities(&self) -> Vec<EnvironmentIdentity> {
        self.kept().keys().copied().collect()
    }

    /// Stops keeping an environment, so that Nix may delete its store paths.
    ///
    /// # Errors
    /// [`ErrorKind::NotFound`]; [`ErrorKind::InUse`] while anyone holds it, which
    /// changes nothing; [`ErrorKind::Io`] when its files could not all be deleted. It is
    /// not kept any more then, and the next [`Self::open`] deletes or restores the rest.
    ///
    /// # Panics
    /// Outside a Tokio runtime. A dropped call still ends the deletion it started.
    pub async fn release(&self, identity: EnvironmentIdentity) -> Result<(), Error> {
        let directory = {
            let mut kept = self.kept();
            let environment = kept
                .get(&identity)
                .ok_or_else(|| env_nix_err!(NotFound, "the environment is not kept"))?;
            // New holders come from this map or from another holder, so one means none.
            if Arc::strong_count(environment) > 1 {
                return Err(env_nix_err!(InUse, "the environment is still in use"));
            }
            let directory = environment.directory.clone();
            kept.remove(&identity);
            directory
        };
        let disk = self.disk.clone();
        blocking(move || disk.remove(&directory)).await
    }

    async fn snapshot(
        &self,
        request: &ShellRequest,
        control: &Control,
    ) -> Result<SourceSnapshot, Error> {
        let git = Git {
            program: &self.config.git,
            root: &request.root,
            reaper: &self.config.reaper,
            control,
        };
        SourceSnapshot::read(&git, &request.inputs).await
    }

    fn kept(&self) -> MutexGuard<'_, BTreeMap<EnvironmentIdentity, Arc<CapturedEnvironment>>> {
        // Every change of the map is a single call, so it is whole after a panic.
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl fmt::Debug for NixEnvironments {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NixEnvironments")
            .field("config", &self.config)
            .field("kept", &self.identities())
            .finish_non_exhaustive()
    }
}

/// Runs file access on the blocking pool.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| env_nix_err!(Io, "file access was interrupted", error))?
}

fn io_failed(error: io::Error) -> Error {
    env_nix_err!(Io, "cannot use the environment directory", error)
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<NixEnvironments>();
    assert_send_sync::<CapturedEnvironment>();
    assert_send_sync::<SourceSnapshot>();
};
