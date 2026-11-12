//! The turn child: `run_turn` in an owned task, reporting over a oneshot.
use crate::prelude::*;

use std::{
    convert::Infallible,
    sync::{Arc, Mutex},
};

use session::RunningTurn;
use tokio::{sync::oneshot, time::Instant};
use turn_engine::{TurnPorts, TurnSpec, run_turn};

use crate::{
    ResolvedModel, ResourcePermit,
    port::{ActorTurnPort, NoBlobSink, NoWorkspace},
};

use super::{SessionActor, TurnChild};

impl SessionActor {
    /// Spawns the engine for a claimed turn; nothing is detached.
    pub(super) fn spawn_turn(
        &mut self,
        running: &RunningTurn,
        model: ResolvedModel,
        permit: ResourcePermit,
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
        let port = ActorTurnPort {
            requests: self.child_tx.clone(),
            db: Arc::clone(&self.db),
            live: Arc::clone(&self.live),
            turn: running.turn_id(),
            profile: model.choice.profile_id,
            resources: Arc::clone(&self.ports.resources),
            store_deadline: parts.store_op_deadline,
            resource_wait: parts.resource_wait_max,
            model_permit: Mutex::new(None),
        };
        let provider = Arc::clone(&model.provider);
        let tools = Arc::clone(&self.ports.tools);
        #[cfg(test)]
        let hang = self.faults.hang_after_turn;
        let (report_tx, report_rx) = oneshot::channel();
        let mut owner = self.new_owner();
        owner
            .spawn("turn", move |cancel| async move {
                let workspace = NoWorkspace::new();
                let ports = TurnPorts {
                    provider: &*provider,
                    tools: &*tools,
                    workspace: &workspace,
                    blobs: &NoBlobSink,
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
            _permit: permit,
        });
        Ok(())
    }
}
