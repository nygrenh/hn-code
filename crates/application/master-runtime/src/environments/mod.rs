//! Captured command environments of projects: configuration, capture, activation and
//! what `run_command` gets.
//!
//! Every change is committed before commands see it, under one lock. What an active
//! environment allows is decided per call: see [`Environments::commands`].
use crate::prelude::*;

use std::{
    collections::HashMap,
    fmt,
    num::NonZeroUsize,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use catalog::{
    Actor, CaptureState, CatalogEntity, ClearEnvironment, EnvironmentConfig, Project,
    ProjectEnvironment, Revision, SaveEnvironment, StalePolicy,
};
use exec::{
    EnvironmentFreshness, EnvironmentProblem, EnvironmentSpec, KeptEnvironment, SourceReport,
};
use id_base::ProjectId;
use integrity_base::EnvironmentIdentity;
use observe_base::tracing::warn;
use runtime_base::{CancellationToken, TaskOwner};
use session_runtime::CommandEnvironments;

use crate::{shared::Shared, startup::now};

use active::{Active, ProjectCommands};
pub use view::{
    ActivateEnvironment, CaptureEnvironment, ConfigureEnvironment, EnvironmentStatus,
    EnvironmentView,
};

mod active;
mod capture;
mod view;

/// Captures that run at once, each a build that may take the whole machine.
const MAX_CAPTURES: NonZeroUsize = NonZeroUsize::MIN.saturating_add(1);

/// The environments of every project.
pub(crate) struct Environments {
    shared: Arc<Shared>,
    active: Active,
    /// Serializes changes and what they release; never held while a capture runs.
    changes: tokio::sync::Mutex<()>,
    running: Mutex<HashMap<ProjectId, CancellationToken>>,
    /// The capture owner's token. The owner itself lives in the runtime, so that dropping
    /// that aborts captures, which hold this value.
    token: CancellationToken,
}

impl fmt::Debug for Environments {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Environments")
            .field("active", &self.active)
            .field("captures", &self.running().len())
            .finish_non_exhaustive()
    }
}

impl Environments {
    /// Loads every project's environment, ends captures a stopped master left running and
    /// releases what no project refers to. Runs no project code.
    ///
    /// Returns the owner that captures are spawned on.
    pub(crate) async fn load(shared: Arc<Shared>) -> Result<(Arc<Self>, TaskOwner), Error> {
        let tasks = TaskOwner::new("environments", MAX_CAPTURES);
        let environments = Self {
            shared,
            active: Active::default(),
            changes: tokio::sync::Mutex::new(()),
            running: Mutex::default(),
            token: tasks.token().clone(),
        };
        for environment in environments.list().await? {
            environments.follow(environment.project_id, Some(&environment));
            // Boxed: starting a runtime is one large future already.
            Box::pin(environments.settled(environment)).await?;
        }
        environments.sweep().await;
        Ok((Arc::new(environments), tasks))
    }

    /// The port that gives the commands of one project their environment.
    pub(crate) fn commands(
        self: &Arc<Self>,
        project_id: ProjectId,
    ) -> Arc<dyn CommandEnvironments> {
        Arc::new(ProjectCommands {
            environments: Arc::clone(self),
            project_id,
        })
    }

    pub(crate) async fn get(&self, project_id: ProjectId) -> Result<EnvironmentView, Error> {
        self.project(project_id).await?;
        let _change = self.changes.lock().await;
        let environment = self.read(project_id).await?;
        Ok(self.view(project_id, environment))
    }

    pub(crate) async fn configure(
        &self,
        command: ConfigureEnvironment,
    ) -> Result<EnvironmentView, Error> {
        let project_id = command.project_id;
        self.open_project(project_id).await?;
        let _change = self.changes.lock().await;
        let current = self.read(project_id).await?;
        if let Some(current) = &current
            && current.config == command.config
        {
            return Ok(self.view(project_id, Some(current.clone())));
        }
        let expected = command.expected_revision;
        check_revision(current.as_ref(), expected)?;
        let at = now()?;
        let environment = match current {
            Some(mut environment) => {
                environment
                    .configure(command.config, at)
                    .map_err(|error| Error::catalog(error, "environment not configured"))?;
                environment
            }
            None => ProjectEnvironment::new(project_id, command.config, at),
        };
        let environment = self.save(environment, expected).await?;
        Ok(self.view(project_id, Some(environment)))
    }

    /// Reads what a capture would use. The project's code does not run.
    pub(crate) async fn inspect(&self, project_id: ProjectId) -> Result<SourceReport, Error> {
        let project = self.open_project(project_id).await?;
        let environment = {
            let _change = self.changes.lock().await;
            self.configured(project_id).await?
        };
        let spec = spec(&project, &environment.config);
        self.shared
            .ports
            .environments
            .inspect(&spec, self.control())
            .await
            .map_err(Error::environment)
    }

    pub(crate) async fn activate(
        &self,
        command: ActivateEnvironment,
        by: Actor,
    ) -> Result<EnvironmentView, Error> {
        let ActivateEnvironment {
            project_id,
            identity,
            stale,
        } = command;
        self.open_project(project_id).await?;
        let _change = self.changes.lock().await;
        let mut environment = self.configured(project_id).await?;
        let expected = environment.revision;
        let is_active = environment
            .active
            .as_ref()
            .is_some_and(|active| active.facts.identity == identity && active.stale == stale);
        environment
            .activate(identity, stale, by, now()?)
            .map_err(|error| Error::catalog(error, "environment not activated"))?;
        let kept = self
            .shared
            .ports
            .environments
            .get(identity)
            .ok_or_else(|| {
                master_runtime_err!(
                    Environment {
                        problem: EnvironmentProblem::NotFound
                    },
                    "the capture is not kept on this machine; capture again"
                )
            })?;
        kept.environment().map_err(Error::environment)?;
        if stale == StalePolicy::Refuse
            && let Some(active) = &environment.active
            && let EnvironmentFreshness::Changed { reason } =
                self.freshness(project_id, &active.facts).await?
        {
            warn!(project = %project_id, %identity, reason, "stale environment not activated");
            return Err(master_runtime_err!(
                Environment {
                    problem: EnvironmentProblem::SourceChanged
                },
                "the source changed since the capture; capture again, or accept the old one"
            ));
        }
        if is_active {
            let environment = self.read(project_id).await?;
            return Ok(self.view(project_id, environment));
        }
        let environment = self.save(environment, Some(expected)).await?;
        drop(kept);
        self.sweep().await;
        Ok(self.view(project_id, Some(environment)))
    }

    /// Returns the project to the baseline and forgets its configuration and captures.
    pub(crate) async fn clear(
        &self,
        project_id: ProjectId,
        expected_revision: Revision,
    ) -> Result<EnvironmentView, Error> {
        self.open_project(project_id).await?;
        let _change = self.changes.lock().await;
        let Some(environment) = self.read(project_id).await? else {
            return Ok(self.view(project_id, None));
        };
        check_revision(Some(&environment), Some(expected_revision))?;
        let clear = ClearEnvironment {
            project_id,
            expected: expected_revision,
            at: now()?,
        };
        let mut write = self.active.write(project_id);
        let store = self.shared.store();
        let cleared = self
            .shared
            .call(store.clear_environment(clear), "environment not cleared")
            .await;
        write.answered();
        if let Err(error) = cleared {
            self.recover(project_id).await;
            return Err(error);
        }
        if let Some(running) = self.running().get(&project_id) {
            running.cancel();
        }
        self.follow(project_id, None);
        self.shared.feeds.bump();
        self.sweep().await;
        Ok(self.view(project_id, None))
    }

    fn running(&self) -> MutexGuard<'_, HashMap<ProjectId, CancellationToken>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn view(
        &self,
        project_id: ProjectId,
        environment: Option<ProjectEnvironment>,
    ) -> EnvironmentView {
        EnvironmentView {
            environment,
            status: self.active.status(project_id),
        }
    }

    async fn project(&self, project_id: ProjectId) -> Result<Project, Error> {
        let store = self.shared.store();
        self.shared
            .call(store.get_project(project_id), "project read failed")
            .await
    }

    /// The project, refused when it is archived.
    async fn open_project(&self, project_id: ProjectId) -> Result<Project, Error> {
        let project = self.project(project_id).await?;
        project
            .ensure_open()
            .map_err(|error| Error::catalog(error, "project is archived"))?;
        Ok(project)
    }

    async fn list(&self) -> Result<Vec<ProjectEnvironment>, Error> {
        let store = self.shared.store();
        self.shared
            .call(store.list_environments(), "environments not read")
            .await
    }

    /// The stored state, with an abandoned capture ended.
    async fn read(&self, project_id: ProjectId) -> Result<Option<ProjectEnvironment>, Error> {
        match self.stored(project_id).await? {
            Some(environment) => self.settled(environment).await.map(Some),
            None => Ok(None),
        }
    }

    /// The stored state, which commands then follow. The caller holds the change lock.
    async fn stored(&self, project_id: ProjectId) -> Result<Option<ProjectEnvironment>, Error> {
        let mut environment = self.find(project_id).await?;
        // Without a stored state, a late write can only add an inactive one.
        if self.active.is_unknown(project_id)
            && let Some(found) = environment
        {
            environment = match self.fence(found).await {
                Ok(fenced) => Some(fenced),
                // The late write came first, so what is stored now is final.
                Err(error) if is_conflict(&error) => self.find(project_id).await?,
                Err(error) => return Err(error),
            };
        }
        self.follow(project_id, environment.as_ref());
        Ok(environment)
    }

    async fn find(&self, project_id: ProjectId) -> Result<Option<ProjectEnvironment>, Error> {
        let mut all = self.list().await?.into_iter();
        Ok(all.find(|environment| environment.project_id == project_id))
    }

    /// Stores the same state under a new revision, so an unanswered write that is still
    /// on its way fails its revision check.
    async fn fence(
        &self,
        mut environment: ProjectEnvironment,
    ) -> Result<ProjectEnvironment, Error> {
        let expected = Some(environment.revision);
        environment
            .renew(now()?)
            .map_err(|error| Error::catalog(error, "environment not saved"))?;
        let save = SaveEnvironment {
            environment,
            expected,
        };
        let store = self.shared.store();
        let fenced = self
            .shared
            .call(store.save_environment(save), "environment not saved")
            .await?;
        self.shared.feeds.bump();
        Ok(fenced)
    }

    async fn configured(&self, project_id: ProjectId) -> Result<ProjectEnvironment, Error> {
        self.read(project_id).await?.ok_or_else(not_configured)
    }

    async fn settled(&self, environment: ProjectEnvironment) -> Result<ProjectEnvironment, Error> {
        let runs = self.running().contains_key(&environment.project_id);
        match environment.capture {
            CaptureState::Running { .. } if !runs => self.interrupt(environment).await,
            _ => Ok(environment),
        }
    }

    /// Commits a change, then lets commands see it.
    async fn save(
        &self,
        environment: ProjectEnvironment,
        expected: Option<Revision>,
    ) -> Result<ProjectEnvironment, Error> {
        let project_id = environment.project_id;
        let save = SaveEnvironment {
            environment,
            expected,
        };
        let mut write = self.active.write(project_id);
        let store = self.shared.store();
        let saved = self
            .shared
            .call(store.save_environment(save), "environment not saved")
            .await;
        write.answered();
        match saved {
            Ok(environment) => {
                self.follow(project_id, Some(&environment));
                self.shared.feeds.bump();
                Ok(environment)
            }
            Err(error) => {
                self.recover(project_id).await;
                Err(error)
            }
        }
    }

    /// After a failed write, which may still commit, follows what is stored.
    async fn recover(&self, project_id: ProjectId) {
        self.active.forget(project_id);
        if let Err(error) = self.stored(project_id).await {
            warn!(project = %project_id, error = %error, "environment state unknown");
        }
    }

    fn follow(&self, project_id: ProjectId, environment: Option<&ProjectEnvironment>) {
        let active = environment.and_then(|environment| environment.active.as_ref());
        let kept = active.and_then(|active| self.kept(active.facts.identity));
        self.active.follow(project_id, environment, kept);
    }

    fn kept(&self, identity: EnvironmentIdentity) -> Option<Arc<dyn KeptEnvironment>> {
        self.shared.ports.environments.get(identity)
    }

    /// Releases kept environments that no project refers to. Calls that still hold one
    /// keep it until a later sweep.
    async fn sweep(&self) {
        let store = &self.shared.ports.environments;
        let kept = store.identities();
        if kept.is_empty() {
            return;
        }
        let used: Vec<_> = match self.list().await {
            Ok(all) => all
                .iter()
                .flat_map(ProjectEnvironment::identities)
                .collect(),
            Err(error) => {
                warn!(error = %error, "unused environments not released");
                return;
            }
        };
        for identity in kept.into_iter().filter(|identity| !used.contains(identity)) {
            if let Err(error) = store.release(identity).await
                && !is_in_use(&error)
            {
                warn!(%identity, error = %error, "unused environment not released");
            }
        }
    }
}

fn is_conflict(error: &Error) -> bool {
    use catalog::ErrorKind as Catalog;
    matches!(
        error.kind(),
        ErrorKind::Catalog {
            kind: Catalog::Conflict { .. } | Catalog::NotFound { .. }
        }
    )
}

fn is_in_use(error: &exec::Error) -> bool {
    let problem = EnvironmentProblem::InUse;
    error.kind() == exec::ErrorKind::Environment { problem }
}

fn spec(project: &Project, config: &EnvironmentConfig) -> EnvironmentSpec {
    EnvironmentSpec {
        root: PathBuf::from(project.repo_path.as_str()),
        shell: config.shell().as_str().to_owned(),
        inputs: config
            .inputs()
            .iter()
            .map(|input| input.as_str().to_owned())
            .collect(),
    }
}

fn check_revision(
    current: Option<&ProjectEnvironment>,
    expected: Option<Revision>,
) -> Result<(), Error> {
    match current {
        Some(current) if Some(current.revision) != expected => Err(master_runtime_err!(
            StaleRevision {
                current: current.revision
            },
            "environment revision is stale"
        )),
        None if expected.is_some() => Err(not_configured()),
        _ => Ok(()),
    }
}

fn not_configured() -> Error {
    master_runtime_err!(
        Catalog {
            kind: catalog::ErrorKind::NotFound {
                entity: CatalogEntity::Environment
            }
        },
        "the project has no environment configuration"
    )
}
