//! The active environment of each project, as calls get it.
use crate::prelude::*;

use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Instant,
};

use base::BoxFuture;
use catalog::{CapturedFacts, ProjectEnvironment, StalePolicy};
use exec::{CommandEnvironment, EnvironmentControl, EnvironmentFreshness, KeptEnvironment};
use id_base::ProjectId;
use integrity_base::EnvironmentIdentity;
use session_runtime::{CommandEnvironments, re_exports::EnvironmentAnswer};

use super::{EnvironmentStatus, Environments, spec};

/// What commands of one project use. A project without a cell uses the baseline.
#[derive(Clone)]
enum Cell {
    Captured {
        kept: Arc<dyn KeptEnvironment>,
        facts: Arc<CapturedFacts>,
        stale: StalePolicy,
    },
    /// Activated, but not kept here.
    Unavailable,
    /// A write was not answered, so the stored state is not known.
    Unknown,
}

/// The cells, shared with the launch checks of running calls.
#[derive(Clone, Default)]
pub(super) struct Active(Arc<Mutex<HashMap<ProjectId, Cell>>>);

impl fmt::Debug for Active {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Active")
            .field("projects", &self.cells().len())
            .finish()
    }
}

impl Active {
    fn cells(&self) -> MutexGuard<'_, HashMap<ProjectId, Cell>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Follows the stored state; `kept` is the active capture when this machine has it.
    pub(super) fn follow(
        &self,
        project_id: ProjectId,
        environment: Option<&ProjectEnvironment>,
        kept: Option<Arc<dyn KeptEnvironment>>,
    ) {
        let active = environment.and_then(|environment| environment.active.as_ref());
        let cell = active.map(|active| match kept {
            Some(kept) if kept.identity() == active.facts.identity => Cell::Captured {
                kept,
                facts: Arc::new(active.facts.clone()),
                stale: active.stale,
            },
            _ => Cell::Unavailable,
        });
        // The old cell is dropped after the lock, since it may be the last holder.
        let _old = match cell {
            Some(cell) => self.cells().insert(project_id, cell),
            None => self.cells().remove(&project_id),
        };
    }

    /// Refuses commands until the stored state is known again.
    pub(super) fn forget(&self, project_id: ProjectId) {
        let _old = self.cells().insert(project_id, Cell::Unknown);
    }

    pub(super) fn is_unknown(&self, project_id: ProjectId) -> bool {
        matches!(self.cells().get(&project_id), Some(Cell::Unknown))
    }

    /// Watches a write of the project's state. Dropped before the store answered, it
    /// refuses commands, since the write may have been committed.
    pub(super) const fn write(&self, project_id: ProjectId) -> Write<'_> {
        Write {
            active: self,
            project_id,
            answered: false,
        }
    }

    pub(super) fn status(&self, project_id: ProjectId) -> EnvironmentStatus {
        match self.cells().get(&project_id) {
            None => EnvironmentStatus::Baseline,
            Some(Cell::Captured { .. }) => EnvironmentStatus::Ready,
            Some(Cell::Unavailable | Cell::Unknown) => EnvironmentStatus::Unavailable,
        }
    }

    fn cell(&self, project_id: ProjectId) -> Option<Cell> {
        self.cells().get(&project_id).cloned()
    }

    /// Whether commands of the project get exactly `identity`; `None` is the baseline.
    fn is_active(&self, project_id: ProjectId, identity: Option<EnvironmentIdentity>) -> bool {
        match self.cells().get(&project_id) {
            None => identity.is_none(),
            Some(Cell::Captured { kept, .. }) => identity == Some(kept.identity()),
            Some(Cell::Unavailable | Cell::Unknown) => false,
        }
    }

    fn check(
        &self,
        project_id: ProjectId,
        identity: Option<EnvironmentIdentity>,
    ) -> exec::LaunchCheck {
        let active = self.clone();
        Arc::new(move || active.is_active(project_id, identity))
    }
}

/// A write whose result commands do not follow yet.
pub(super) struct Write<'a> {
    active: &'a Active,
    project_id: ProjectId,
    answered: bool,
}

impl Write<'_> {
    pub(super) const fn answered(&mut self) {
        self.answered = true;
    }
}

impl Drop for Write<'_> {
    fn drop(&mut self) {
        if !self.answered {
            self.active.forget(self.project_id);
        }
    }
}

/// The environment port of one project's sessions.
pub(super) struct ProjectCommands {
    pub(super) environments: Arc<Environments>,
    pub(super) project_id: ProjectId,
}

impl CommandEnvironments for ProjectCommands {
    fn acquire(&self) -> BoxFuture<'_, EnvironmentAnswer> {
        Box::pin(self.environments.acquire(self.project_id))
    }
}

impl Environments {
    /// Decides what the next command gets. It never falls back to the baseline: that
    /// would run it without what the user activated.
    async fn acquire(&self, project_id: ProjectId) -> EnvironmentAnswer {
        if self.active.is_unknown(project_id) {
            let _change = self.changes.lock().await;
            if let Err(error) = self.stored(project_id).await {
                return refused(&format!("the project's environment is not known: {error}"));
            }
        }
        let (kept, facts, stale) = match self.active.cell(project_id) {
            None => {
                let check = self.active.check(project_id, None);
                return EnvironmentAnswer::Ready(CommandEnvironment::baseline(check));
            }
            Some(Cell::Unknown) => {
                return refused("the project's environment is being changed; try again");
            }
            Some(Cell::Unavailable) => {
                return refused(
                    "the project's captured environment is not available on this machine. The \
                     user must capture and activate it again, or clear it",
                );
            }
            Some(Cell::Captured { kept, facts, stale }) => (kept, facts, stale),
        };
        if stale == StalePolicy::Refuse {
            let answer = self.freshness(project_id, &facts).await;
            match answer {
                Ok(EnvironmentFreshness::Unchanged) => {}
                Ok(EnvironmentFreshness::Changed { reason }) => {
                    return refused(&format!(
                        "the project's environment is out of date: {reason}. The user must \
                         capture and activate it again, or accept the old one"
                    ));
                }
                Err(error) => {
                    return refused(&format!(
                        "it is not known whether the project's environment is up to date: {error}. \
                         The user can check the environment, or accept it as it is"
                    ));
                }
            }
        }
        let check = self.active.check(project_id, Some(kept.identity()));
        match CommandEnvironment::captured(kept, check) {
            Ok(environment) => EnvironmentAnswer::Ready(environment),
            Err(error) => refused(&format!("the project's environment is unusable: {error}")),
        }
    }

    /// Compares the inputs with the source of `facts`, read with the configuration it
    /// was captured with.
    pub(super) async fn freshness(
        &self,
        project_id: ProjectId,
        facts: &CapturedFacts,
    ) -> Result<EnvironmentFreshness, Error> {
        let project = self.project(project_id).await?;
        let spec = spec(&project, &facts.config);
        self.shared
            .ports
            .environments
            .probe(&spec, facts.source, self.control())
            .await
            .map_err(Error::environment)
    }

    /// Bounds a check of the inputs.
    pub(super) fn control(&self) -> EnvironmentControl {
        EnvironmentControl {
            cancellation: self.token.child(),
            deadline: Instant::now() + self.shared.config.parts().environment_check_deadline,
        }
    }
}

fn refused(text: &str) -> EnvironmentAnswer {
    EnvironmentAnswer::Refused(text.to_owned())
}
