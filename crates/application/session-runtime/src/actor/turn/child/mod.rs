//! The turn child: `run_turn` in an owned task, reporting over a oneshot.
use crate::prelude::*;

use std::{convert::Infallible, sync::Arc};

use agent::{FileAccess, ToolPorts};
use folder::WorkspaceHandle;
use session::{RunningTurn, re_exports::Mode};
use tokio::{sync::oneshot, time::Instant};
use turn_engine::{OpeningSummary, OtherWriter, TurnPorts, TurnSpec, run_turn};

use crate::{
    ModelPurpose, ModelRequest, WorkOrigin,
    active_slot::ActiveGuard,
    port::{ActorTurnPort, TurnPortParts},
    project_folder::{ChangeRecorder, LazyHandle, SessionBlobSink},
    prompt::system_prompt,
    script_files::ScriptFileAccess,
    work_slots::WorkSlots,
};

use super::{ChildReport, ReadyTurn, SessionActor, TurnChild};

impl SessionActor {
    /// Spawns the engine for a claimed turn; nothing is detached.
    pub(super) fn spawn_turn(
        &mut self,
        running: &RunningTurn,
        ready: ReadyTurn,
        share: ActiveGuard,
    ) -> Result<(), Error> {
        let ReadyTurn {
            model,
            switched,
            opening,
        } = ready;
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
                self.ports.project.folder.as_path(),
                &model.choice.model,
                &self.ports.tools,
            )),
            budget: model.budget,
            config: parts.turn,
            first_event_max: model.first_event_max,
            model: model.choice.model.clone(),
            switched,
        };
        let project = &self.ports.project;
        let handle: Arc<dyn WorkspaceHandle> = Arc::new(LazyHandle::new(
            project.folder.as_path().to_path_buf(),
            project.file_limits,
            project.data_dir.clone(),
        ));
        let scratch = project.scratch_dir.clone();
        let access = match running.mode() {
            Mode::Agent => FileAccess::ReadWrite,
            Mode::Plan => FileAccess::ScratchOnly,
            Mode::Ask => FileAccess::ReadOnly,
        };
        let files = ScriptFileAccess::new(
            Arc::clone(&handle),
            &scratch,
            access,
            parts.script_files,
            self.ports.blocking.clone(),
        );
        let place = self.ports.resources.model_place(ModelRequest::of_session(
            model.server.clone(),
            self.key.session_id,
            ModelPurpose::Turn,
        ));
        let slots = Arc::new(WorkSlots::new(
            self.active.clone(),
            WorkOrigin::Person,
            share,
            place,
        ));
        let other = opening.as_ref().and_then(|opening| opening.writer.as_ref());
        let writer = other.map(|other| {
            slots.at(self.ports.resources.model_place(ModelRequest::of_session(
                other.server.clone(),
                self.key.session_id,
                ModelPurpose::Summary,
            )))
        });
        let other_system = other.map(|other| {
            let folder = self.ports.project.folder.as_path();
            system_prompt(folder, &other.choice.model, &self.ports.tools)
        });
        let port_parts = TurnPortParts {
            slots: Arc::clone(&slots),
            writer,
            requests: self.child_tx.clone(),
            db: Arc::clone(&self.db),
            live: Arc::clone(&self.live),
            turn: running.turn_id(),
            item: running.item_id(),
            operations: self.ports.operations.clone(),
            folder: self.folder.clone(),
            changes: Arc::clone(&changes),
            environment: Arc::clone(&self.ports.environment),
            spools: Arc::clone(&self.ports.spools),
            blobs: Arc::clone(&self.ports.blobs),
            files,
            store_deadline: parts.store_op_deadline,
        };
        let provider = Arc::clone(&model.provider);
        let tools = Arc::clone(&self.ports.tools);
        let executor = Arc::clone(&self.ports.executor);
        let blocking = self.ports.blocking.clone();
        let sink = SessionBlobSink(Arc::clone(&self.ports.blobs));
        #[cfg(test)]
        let hang = self.faults.hang_after_turn;
        let (report_tx, report_rx) = oneshot::channel();
        let mut owner = self.new_owner();
        owner
            .spawn("turn", move |cancel| async move {
                let port = ActorTurnPort::new(port_parts, cancel.clone());
                let ports = TurnPorts {
                    provider: &*provider,
                    tools: &tools,
                    tool_ports: ToolPorts {
                        workspace: handle,
                        blocking: &blocking,
                        executor: &*executor,
                        blobs: &sink,
                        operations: &port,
                        ledger: None,
                        scratch: Some(&scratch),
                    },
                    port: &port,
                    opening: opening.as_ref().map(|opening| OpeningSummary {
                        choice: opening.choice,
                        writer: opening.writer.as_ref().map(|other| OtherWriter {
                            provider: &*other.provider,
                            model: other.choice.clone(),
                            system: other_system,
                            budget: other.budget,
                            first_event_max: other.first_event_max,
                        }),
                        refused: opening.refused,
                    }),
                };
                let report = Box::pin(run_turn(spec, ports, cancel)).await;
                port.leave_model();
                #[cfg(test)]
                if hang {
                    std::future::pending::<()>().await;
                }
                let changes = if port.has_active_tool_operations() {
                    observe_base::tracing::warn!(
                        "folder comparison unavailable while physical work remains"
                    );
                    None
                } else {
                    changes.finish().await
                };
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
            model,
            report: Some(report_rx),
            started: Instant::now(),
            drain_deadline: None,
            stop: None,
            _slots: slots,
        });
        self.measure_usage()
    }
}
