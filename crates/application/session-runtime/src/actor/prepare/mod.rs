//! Commits the steps of a child's worktree preparation (S3-3 §3.5 "Workspace prepare").
use crate::prelude::*;

use session::{
    WorkspacePrepared,
    re_exports::{BoundedText, ExecutionAttempt},
};
use work_queue::{Actor, AttemptAction, AttemptState};

use crate::workspace::PrepareStep;

use super::{SessionActor, now};

impl SessionActor {
    /// One prepare step: `Begin` answers `false` when already prepared.
    pub(super) async fn on_prepare(&mut self, step: PrepareStep) -> Result<bool, Error> {
        let at = now()?;
        let mut builder = self.session.begin(at);
        match step {
            PrepareStep::Begin { item, attempt } => {
                if self.session.state().workspace().is_some() {
                    return Ok(false);
                }
                builder.attempt_started(ExecutionAttempt {
                    id: attempt,
                    item,
                    action: AttemptAction::WorkspacePrepare,
                    state: AttemptState::Started,
                });
            }
            PrepareStep::Done {
                attempt,
                branch,
                base,
            } => {
                let project_id = self.ports.project.project_id;
                let branch = BoundedText::new(branch).map_err(|source| {
                    session_runtime_err!(Workspace, "worktree branch is too long", source)
                })?;
                let id = session::IdSource::event_id(&mut self.ids)
                    .map_err(|source| Error::session(source, "id minting failed"))?;
                builder
                    .event(
                        id,
                        Actor::Master,
                        WorkspacePrepared {
                            project_id,
                            branch,
                            base_revision: base,
                            attempt_id: attempt,
                        },
                    )
                    .map_err(|source| Error::session(source, "prepare record rejected"))?;
            }
            PrepareStep::Failed { attempt } => builder.attempt_finished(attempt),
        }
        let planned = builder
            .finish()
            .map_err(|source| Error::session(source, "prepare commit rejected"))?;
        self.commit(planned).await?;
        Ok(true)
    }
}
