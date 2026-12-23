//! One owned capture: runs the store and records how it ended.
use crate::prelude::*;

use std::{sync::Arc, time::Instant};

use catalog::{
    Actor, CaptureFailure, CapturedFacts, EnvironmentLabel, EnvironmentMessage, Precondition,
    Project, ProjectEnvironment, VariableName,
};
use exec::{EnvironmentControl, EnvironmentProblem, EnvironmentSpec, KeptEnvironment};
use id_base::ProjectId;
use integrity_base::SourceIdentity;
use observe_base::tracing::{info, warn};
use runtime_base::{CancellationToken, TaskOwner};

use crate::startup::now;

use super::{CaptureEnvironment, EnvironmentView, Environments, spec};

const INTERRUPTED: &str = "the master stopped while the capture ran";

impl Environments {
    /// Commits the approved attempt, then runs it as an owned task.
    pub(crate) async fn capture(
        self: &Arc<Self>,
        tasks: &tokio::sync::Mutex<TaskOwner>,
        command: CaptureEnvironment,
        by: Actor,
    ) -> Result<EnvironmentView, Error> {
        let CaptureEnvironment { project_id, source } = command;
        let project = self.open_project(project_id).await?;
        let _change = self.changes.lock().await;
        let mut environment = self.configured(project_id).await?;
        if matches!(environment.capture, catalog::CaptureState::Running { source: running, .. } if running == source)
        {
            // A retry after a lost reply.
            return Ok(self.view(project_id, Some(environment)));
        }
        // A cleared capture may still be stopping.
        if self.running().contains_key(&project_id) {
            return Err(master_runtime_err!(
                Catalog {
                    kind: catalog::ErrorKind::PreconditionFailed {
                        reason: Precondition::CaptureRunning
                    }
                },
                "an environment capture is still running"
            ));
        }
        let expected = environment.revision;
        environment
            .begin_capture(source, by, now()?)
            .map_err(|error| Error::catalog(error, "capture not started"))?;
        let environment = self.save(environment, Some(expected)).await?;
        if let Err(error) = self.spawn(tasks, &project, &environment, source).await {
            self.record_failure(
                environment,
                CaptureFailure::Internal,
                "the capture could not start",
            )
            .await?;
            return Err(error);
        }
        Ok(self.view(project_id, Some(environment)))
    }

    /// Asks a running capture to stop. It records its own end.
    pub(crate) async fn cancel_capture(
        &self,
        project_id: ProjectId,
    ) -> Result<EnvironmentView, Error> {
        let _change = self.changes.lock().await;
        let environment = self.configured(project_id).await?;
        if let Some(running) = self.running().get(&project_id) {
            running.cancel();
        }
        Ok(self.view(project_id, Some(environment)))
    }

    async fn spawn(
        self: &Arc<Self>,
        tasks: &tokio::sync::Mutex<TaskOwner>,
        project: &Project,
        environment: &ProjectEnvironment,
        source: SourceIdentity,
    ) -> Result<(), Error> {
        let project_id = project.project_id;
        let spec = spec(project, &environment.config);
        let task = Arc::clone(self);
        let config = environment.config.clone();
        let mut tasks = tasks.lock().await;
        tasks
            .spawn("environment-capture", move |token| {
                // Registered before the task can end.
                task.running().insert(project_id, token.clone());
                let guard = Registered {
                    environments: Arc::clone(&task),
                    project_id,
                    armed: true,
                };
                async move {
                    let mut guard = guard;
                    let result = task.build(&spec, source, &token).await;
                    let result =
                        result.and_then(|kept| Ok((facts(kept.as_ref(), source, config)?, kept)));
                    let ended = task.finish(project_id, source, result).await;
                    guard.armed = false;
                    if let Err(error) = ended {
                        // The next read of the project ends the attempt.
                        warn!(project = %project_id, error = %error, "capture end not recorded");
                    }
                    Ok::<(), Error>(())
                }
            })
            .map_err(|source| Error::runtime(source, "capture not started"))
    }

    async fn build(
        &self,
        spec: &EnvironmentSpec,
        source: SourceIdentity,
        token: &CancellationToken,
    ) -> Result<Arc<dyn KeptEnvironment>, Error> {
        let control = EnvironmentControl {
            cancellation: token.clone(),
            deadline: Instant::now() + self.shared.config.parts().environment_capture_deadline,
        };
        self.shared
            .ports
            .environments
            .capture(spec, source, control)
            .await
            .map_err(Error::environment)
    }

    /// Records the end, unless the environment was cleared meanwhile.
    async fn finish(
        &self,
        project_id: ProjectId,
        source: SourceIdentity,
        result: Result<(CapturedFacts, Arc<dyn KeptEnvironment>), Error>,
    ) -> Result<(), Error> {
        let _change = self.changes.lock().await;
        let environment = self.read(project_id).await;
        self.running().remove(&project_id);
        let Some(mut environment) = environment? else {
            drop(result);
            self.sweep().await;
            return Ok(());
        };
        match result {
            Ok((facts, kept)) => {
                let expected = environment.revision;
                let identity = facts.identity;
                environment
                    .finish_capture(facts)
                    .map_err(|error| Error::catalog(error, "capture not recorded"))?;
                self.save(environment, Some(expected)).await?;
                drop(kept);
                info!(project = %project_id, %source, %identity, "environment captured");
            }
            Err(error) => {
                warn!(project = %project_id, %source, error = %error, "environment capture failed");
                let (failure, message) = if self.token.is_cancelled() {
                    (CaptureFailure::Interrupted, INTERRUPTED.to_owned())
                } else {
                    (failure(&error), error.to_string())
                };
                self.record_failure(environment, failure, &message).await?;
            }
        }
        self.sweep().await;
        Ok(())
    }

    /// Ends an attempt that no task runs any more, after a crash or a lost write.
    pub(super) async fn interrupt(
        &self,
        environment: ProjectEnvironment,
    ) -> Result<ProjectEnvironment, Error> {
        self.record_failure(environment, CaptureFailure::Interrupted, INTERRUPTED)
            .await
    }

    async fn record_failure(
        &self,
        mut environment: ProjectEnvironment,
        failure: CaptureFailure,
        message: &str,
    ) -> Result<ProjectEnvironment, Error> {
        let expected = environment.revision;
        environment
            .fail_capture(failure, message_of(message)?, now()?)
            .map_err(|error| Error::catalog(error, "capture failure not recorded"))?;
        self.save(environment, Some(expected)).await
    }
}

/// Unregisters a capture whose task was dropped before it recorded its end.
struct Registered {
    environments: Arc<Environments>,
    project_id: ProjectId,
    /// Cleared once the end is recorded: a later capture may have registered by then.
    armed: bool,
}

impl Drop for Registered {
    fn drop(&mut self) {
        if self.armed {
            self.environments.running().remove(&self.project_id);
        }
    }
}

fn facts(
    kept: &dyn KeptEnvironment,
    source: SourceIdentity,
    config: catalog::EnvironmentConfig,
) -> Result<CapturedFacts, Error> {
    let label = |text: &str| {
        EnvironmentLabel::try_from(text)
            .map_err(|error| Error::catalog(error, "capture has an unusable label"))
    };
    let variables = kept
        .variables()
        .into_iter()
        .map(VariableName::try_from)
        .collect::<Result<_, _>>()
        .map_err(|error| Error::catalog(error, "capture has an unusable variable name"))?;
    Ok(CapturedFacts {
        identity: kept.identity(),
        source,
        config,
        commit: label(kept.commit())?,
        system: label(kept.system())?,
        variables,
        at: now()?,
    })
}

/// Fits `text` into a stored message, cut at a character.
fn message_of(text: &str) -> Result<EnvironmentMessage, Error> {
    let end = text.floor_char_boundary(EnvironmentMessage::MAX_BYTES);
    EnvironmentMessage::try_from(text.get(..end).unwrap_or_default())
        .map_err(|error| Error::catalog(error, "capture failure not described"))
}

fn failure(error: &Error) -> CaptureFailure {
    let ErrorKind::Environment { problem } = error.kind() else {
        return CaptureFailure::Internal;
    };
    match problem {
        EnvironmentProblem::InvalidRequest => CaptureFailure::InvalidRequest,
        EnvironmentProblem::Unavailable => CaptureFailure::Unavailable,
        EnvironmentProblem::UnsupportedPlatform => CaptureFailure::UnsupportedPlatform,
        EnvironmentProblem::UnsupportedVersion => CaptureFailure::UnsupportedVersion,
        EnvironmentProblem::DirtySource => CaptureFailure::DirtySource,
        EnvironmentProblem::UnpinnedSource => CaptureFailure::UnpinnedSource,
        EnvironmentProblem::SourceChanged => CaptureFailure::SourceChanged,
        EnvironmentProblem::TooLarge => CaptureFailure::TooLarge,
        EnvironmentProblem::Evaluation => CaptureFailure::Evaluation,
        EnvironmentProblem::Secret => CaptureFailure::Secret,
        EnvironmentProblem::TimedOut => CaptureFailure::TimedOut,
        EnvironmentProblem::Cancelled => CaptureFailure::Cancelled,
        EnvironmentProblem::InvalidOutput
        | EnvironmentProblem::Cleanup
        | EnvironmentProblem::InUse
        | EnvironmentProblem::NotFound
        | EnvironmentProblem::Io => CaptureFailure::Internal,
    }
}
