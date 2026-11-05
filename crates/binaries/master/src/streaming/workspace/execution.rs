use crate::prelude::*;

use super::{ExecutionRuntime, bounded_text, control, io_error};
use crate::Error;
use exec::{Cancellation, CommandExecutor, CommandRequest, CommandResult};
use std::time::Duration;

impl ExecutionRuntime {
    pub(crate) async fn execute_session_command(
        &self,
        session_id: id_base::Id,
        command: CommandRequest,
        cancellation: Cancellation,
    ) -> Result<CommandResult, Error> {
        let output_limit = command.output_limit();
        let operation = control()?;
        let preparation =
            Box::pin(self.session_workspace_controlled(session_id, true, operation.clone()));
        tokio::pin!(preparation);
        let workspace = loop {
            tokio::select! {
                result = &mut preparation => break result?,
                () = tokio::time::sleep(Duration::from_millis(10)) => if cancellation.is_cancelled() {
                    operation.cancel();
                    // Keep polling so any started Git child is killed/drained.
                    let _prepared = preparation.await;
                    return Err(master_err!(Model, "model tool execution was cancelled"));
                }
            }
        };
        if cancellation.is_cancelled() {
            return Err(master_err!(Model, "model tool execution was cancelled"));
        }
        let result = self
            .executor
            .execute(workspace.worktree.path(), command, cancellation)
            .await
            .map_err(|error| master_err!(Service, "session command execution failed", error))?;
        // Persist the latest bounded output outside the user's checkout. Full
        // bounded captures also live in the configured content-addressed store.
        super::super::store_execution_output(&self.blobs, result.stdout(), output_limit).await?;
        super::super::store_execution_output(&self.blobs, result.stderr(), output_limit).await?;
        let (text, truncated) = bounded_text(super::super::format_tool_output(&result), 31 * 1024);
        let text = if truncated {
            format!("{text}\n...output truncated...")
        } else {
            text
        };
        tokio::fs::write(workspace.journal_path.with_extension("output"), text)
            .await
            .map_err(io_error)?;
        Ok(result)
    }
}
