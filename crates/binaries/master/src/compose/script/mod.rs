//! The tools offered to models: `run_script` over the built-in workspace tools.
use crate::prelude::*;

use std::{path::Path, sync::Arc};

use agent::{OperationSupervisor, ToolComposition};
use agent_script::{ScriptTool, ScriptToolConfig, SessionOperations};
use id_base::SessionId;
use master_runtime::OperationIndex;
use observe_base::tracing::warn;
use process_tree_base::TreeReaper;
use tools_workspace::WorkspaceTools;

/// The helper's empty working directory, inside the data directory.
const HELPER_DIR: &str = "script-host";

/// Finds a session's operation supervisor in the runtime's index.
struct Operations(OperationIndex);

impl SessionOperations for Operations {
    fn supervisor(&self, session: SessionId) -> Option<Arc<dyn OperationSupervisor>> {
        self.0.supervisor(session)
    }
}

/// Composes the native tools with one script tool, whose helper slots all sessions share.
///
/// The helper is the sibling of the running executable, resolved here. A missing one is
/// logged and fails the turns that need it, until it is installed.
///
/// # Errors
///
/// `Runtime` when a built-in tool is invalid or the running executable is unknown.
pub(crate) fn tools(
    root: &Path,
    reaper: TreeReaper,
    operations: OperationIndex,
) -> Result<ToolComposition, Error> {
    let helper = agent_script::sibling_helper()
        .map_err(|error| master_err!(Runtime, "script helper not located", error))?;
    if !helper.is_file() {
        warn!(helper = %helper.display(), "script helper missing; turns that run scripts will fail");
    }
    let native = WorkspaceTools::try_new()
        .map_err(|error| master_err!(Runtime, "workspace tools not built", error))?;
    let script = ScriptTool::new(ScriptToolConfig {
        helper,
        directory: root.join(HELPER_DIR),
        reaper,
        operations: Arc::new(Operations(operations)),
    })
    .map_err(|error| master_err!(Runtime, "script tool not built", error))?;
    ToolComposition::try_new(Arc::new(native), Arc::new(script))
        .map_err(|error| master_err!(Runtime, "tools not composed", error))
}
