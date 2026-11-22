//! The turn child: `run_turn` in an owned task, reporting over a oneshot.
use crate::prelude::*;

use std::{convert::Infallible, sync::Arc};

use agent::ToolPorts;
use session::RunningTurn;
use tokio::{sync::oneshot, time::Instant};
use turn_engine::{TurnPorts, TurnSpec, run_turn};
use worktree::WorkspaceHandle;

use crate::{
    ResolvedModel,
    port::{ActorTurnPort, TurnPortParts},
    workspace::{LazyHandle, SessionBlobSink},
};

use super::{SessionActor, TurnChild};

impl SessionActor {
    /// Spawns the engine for a claimed turn; nothing is detached.
    pub(super) fn spawn_turn(
        &mut self,
        running: &RunningTurn,
        model: ResolvedModel,
    ) -> Result<(), Error> {
        let parts = *self.config.parts();
        let spec = TurnSpec {
            session_id: self.key.session_id,
            turn_id: running.turn_id(),
            mode: running.mode(),
            system: model.system.clone(),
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
            workspace: self.workspace.clone(),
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
            project.worktree.as_path().to_path_buf(),
            project.file_limits,
        ));
        #[cfg(test)]
        let hang = self.faults.hang_after_turn;
        let (report_tx, report_rx) = oneshot::channel();
        let mut owner = self.new_owner();
        owner
            .spawn("turn", move |cancel| async move {
                let port = ActorTurnPort::new(port_parts, cancel.clone());
                let ports = TurnPorts {
                    provider: &*provider,
                    tools: &*tools,
                    tool_ports: ToolPorts {
                        workspace: handle,
                        blocking: &blocking,
                        executor: &*executor,
                        blobs: &sink,
                    },
                    port: &port,
                };
                let report = Box::pin(run_turn(spec, ports, cancel)).await;
                #[cfg(test)]
                if hang {
                    std::future::pending::<()>().await;
                }
                // The actor may already have given up on this turn.
                let _gone = report_tx.send(report);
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
