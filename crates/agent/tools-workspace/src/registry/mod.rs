//! The registry of built-in workspace tools and descriptor helpers.
use crate::prelude::*;

use agent::{
    EffectSet, OutputKind, PolicySubject, StaticToolRegistry, Tool, ToolDeadlines, ToolDescriptor,
    ToolName, ToolRegistry,
};
use std::{fmt, sync::Arc, time::Duration};

use crate::{
    EditTool, FindFilesTool, ReadFileTool, RunCommandTool, SearchTool, WriteTool,
    args::{slash_path, workspace_path},
};

/// `read_file`, `search`, `find_files`, `edit`, `write` and `run_command`, in that order.
///
/// Dispatch goes only through [`ToolRegistry::get`]; an unknown name is `None`.
pub struct WorkspaceTools {
    registry: StaticToolRegistry,
}

impl WorkspaceTools {
    /// Builds the registry.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Internal`] if a built-in descriptor is refused. No side effects.
    pub fn try_new() -> Result<Self, Error> {
        let registry = StaticToolRegistry::try_new(Self::tools()?).map_err(internal)?;
        Ok(Self { registry })
    }

    /// Builds the tools, for a caller that composes them with other sources.
    ///
    /// # Errors
    ///
    /// As [`Self::try_new`].
    pub fn tools() -> Result<Vec<Arc<dyn Tool>>, Error> {
        Ok(vec![
            Arc::new(ReadFileTool::try_new()?),
            Arc::new(SearchTool::try_new()?),
            Arc::new(FindFilesTool::try_new()?),
            Arc::new(EditTool::try_new()?),
            Arc::new(WriteTool::try_new()?),
            Arc::new(RunCommandTool::try_new()?),
        ])
    }
}

impl ToolRegistry for WorkspaceTools {
    fn descriptors(&self) -> &[ToolDescriptor] {
        self.registry.descriptors()
    }

    fn get(&self, name: &str) -> Option<&dyn Tool> {
        self.registry.get(name)
    }
}

impl fmt::Debug for WorkspaceTools {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WorkspaceTools")
            .field("registry", &self.registry)
            .finish()
    }
}

/// Builds a built-in descriptor; `deadlines` is (default, max).
pub(crate) fn describe(
    name: &str,
    description: &str,
    schema: &str,
    effects: EffectSet,
    deadlines: (Duration, Duration),
    output: OutputKind,
) -> Result<ToolDescriptor, Error> {
    let name = ToolName::try_new(name).map_err(internal)?;
    let deadlines = ToolDeadlines::try_new(deadlines.0, deadlines.1).map_err(internal)?;
    ToolDescriptor::try_new(name, description, schema, effects, deadlines, output).map_err(internal)
}

/// The subject of a call that touches one path; opaque when the path is invalid.
pub(crate) fn path_subject(path: &str) -> PolicySubject {
    workspace_path(path).map_or_else(
        |_| PolicySubject::opaque(),
        |path| PolicySubject::from_paths(vec![slash_path(&path)]),
    )
}

fn internal(error: agent::Error) -> Error {
    tools_workspace_err!(Internal, "built-in tool descriptor is invalid", error)
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<WorkspaceTools>();
};
