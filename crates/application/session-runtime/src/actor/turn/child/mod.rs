//! The turn child: `run_turn` in an owned task, reporting over a oneshot.
use crate::prelude::*;

use std::{convert::Infallible, sync::Arc};

use agent::ToolPorts;
use folder::WorkspaceHandle;
use session::RunningTurn;
use tokio::{sync::oneshot, time::Instant};
use turn_engine::{TurnPorts, TurnSpec, run_turn};

use crate::{
    ResolvedModel,
    port::{ActorTurnPort, TurnPortParts},
    project_folder::{ChangeRecorder, LazyHandle, SessionBlobSink},
};

use super::{ChildReport, SessionActor, TurnChild};

/// The system prompt of every regular turn: the mode text below, the project
/// folder and the model's name appended. The title job keeps its own prompt.
fn system_prompt(folder: &str, model: &str) -> String {
    format!(
        "You are {model}, a coding agent.\n\
         \n\
         Help the user understand, develop, and maintain software using the \
         available tools.\n\
         \n\
         Architecture:\n\
         - You run as part of hn-code, a distributed coding-agent system. \
         A master daemon on the user's machine hosts the agent loop: it runs \
         you, and your turns execute directly against the user's git \
         repositories.\n\
         - A shared work queue is the control surface. Clients — terminal, \
         desktop app, or other devices — write to the queue (queueing work, \
         answering approvals, steering), and the master reads the queue to \
         decide what it works on next. You never run outside this loop.\n\
         - Every client sees the same queue and session state. Treat the \
         queue as the single source of truth; do not assume you are the \
         only actor.\n\
         \n\
         Guidelines:\n\
         - Read and follow applicable AGENTS.md files, if available.\n\
         - Inspect relevant code before making changes.\n\
         - Follow existing project conventions.\n\
         - Prefer simple, focused solutions.\n\
         - Preserve unrelated user changes.\n\
         - Verify your work when practical.\n\
         - Communicate concisely and reference relevant file paths.\n\
         \n\
         Current working directory: {folder}\n",
    )
}

impl SessionActor {
    /// Spawns the engine for a claimed turn; nothing is detached.
    pub(super) fn spawn_turn(
        &mut self,
        running: &RunningTurn,
        model: ResolvedModel,
    ) -> Result<(), Error> {
        let parts = *self.config.parts();
        let changes = Arc::new(ChangeRecorder::new(
            Arc::clone(&self.ports.tracker),
            &self.ports.project,
            self.ports.blocking.clone(),
            parts.workspace_op_deadline,
        ));
        let spec = TurnSpec {
            session_id: self.key.session_id,
            turn_id: running.turn_id(),
            mode: running.mode(),
            system: Some(system_prompt(
                self.ports
                    .project
                    .folder
                    .as_path()
                    .to_string_lossy()
                    .as_ref(),
                model.choice.model.as_ref(),
            )),
            budget: model.budget,
            config: parts.turn,
        };
        let port_parts = TurnPortParts {
            requests: self.child_tx.clone(),
            db: Arc::clone(&self.db),
            live: Arc::clone(&self.live),
            turn: running.turn_id(),
            item: running.item_id(),
            profile: model.choice.profile_id,
            resources: Arc::clone(&self.ports.resources),
            folder: self.folder.clone(),
            changes: Arc::clone(&changes),
            spools: Arc::clone(&self.ports.spools),
            blobs: Arc::clone(&self.ports.blobs),
            store_deadline: parts.store_op_deadline,
            resource_wait: parts.resource_wait_max,
        };
        let provider = Arc::clone(&model.provider);
        let tools = Arc::clone(&self.ports.tools);
        let executor = Arc::clone(&self.ports.executor);
        let blocking = self.ports.blocking.clone();
        let sink = SessionBlobSink(Arc::clone(&self.ports.blobs));
        let project = &self.ports.project;
        let handle: Arc<dyn WorkspaceHandle> = Arc::new(LazyHandle::new(
            project.folder.as_path().to_path_buf(),
            project.file_limits,
            project.data_dir.clone(),
        ));
        #[cfg(test)]
        let hang = self.faults.hang_after_turn;
        let (report_tx, report_rx) = oneshot::channel();
        let mut owner = self.new_owner();
        owner
            .spawn("turn", move |cancel| async move {
                let port = ActorTurnPort::new(port_parts, cancel.clone());
                let operations = agent::OperationLedger::new();
                let ports = TurnPorts {
                    provider: &*provider,
                    tools: &*tools,
                    tool_ports: ToolPorts {
                        workspace: handle,
                        blocking: &blocking,
                        executor: &*executor,
                        blobs: &sink,
                        operations: &operations,
                    },
                    port: &port,
                };
                let report = Box::pin(run_turn(spec, ports, cancel)).await;
                #[cfg(test)]
                if hang {
                    std::future::pending::<()>().await;
                }
                let changes = changes.finish().await;
                // The actor may already have given up on this turn.
                let _gone = report_tx.send(ChildReport {
                    turn: report,
                    changes,
                });
                Ok::<(), Infallible>(())
            })
            .map_err(|source| session_runtime_err!(Internal, "turn task not started", source))?;
        self.turn = Some(TurnChild {
            item: running.item_id(),
            turn: running.turn_id(),
            owner,
            report: Some(report_rx),
            started: Instant::now(),
            drain_deadline: None,
            stop: None,
        });
        Ok(())
    }
}
