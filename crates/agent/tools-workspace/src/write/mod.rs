//! `write{path, content}`: create or replace a whole file.
use crate::prelude::*;

use agent::{
    BodyKind, Effect, FileChange, OutputKind, PolicySubject, Prepared, StructuredDiff, Tool,
    ToolArgs, ToolContext, ToolDescriptor, ToolOutcome, ToolPorts,
};
use base::BoxFuture;
use folder::{EntryKind, ReadWindow, WorkspaceHandle, WorkspacePath};
use serde::Deserialize;
use std::{fmt, time::Duration};

use crate::{
    args::{from_folder, parse, relative_path, slash_path, workspace_path},
    bounded::blocking,
    diff::file_diff,
    edit::{WRITE_RESULT, diff_outcome},
    registry::{describe, path_subject},
    report::{Meta, finish, refused, unfinished},
    shape::{Decl, REQ, Ty, signature},
};

const NAME: &str = "write";
const DESCRIPTION: &str = "Create a workspace file, or replace its whole contents. Missing \
    parent directories are created. Prefer `edit` for changes to part of a file.";
const SCHEMA: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"File path relative to the workspace root"},"content":{"type":"string","description":"The complete new file contents"}},"required":["path","content"],"additionalProperties":false}"#;

const INPUT: &[Decl] = &[
    (
        "path",
        Ty::Text,
        REQ,
        "File path relative to the workspace root.",
    ),
    ("content", Ty::Text, REQ, "The complete new file contents."),
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    path: String,
    content: String,
}

/// Writes a whole file; see the crate docs.
pub struct WriteTool {
    descriptor: ToolDescriptor,
}

impl WriteTool {
    /// Builds the tool.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Internal`] if the built-in descriptor is refused. No side effects.
    pub fn try_new() -> Result<Self, Error> {
        let descriptor = describe(
            NAME,
            DESCRIPTION,
            SCHEMA,
            Effect::WriteWorkspace.into(),
            (Duration::from_secs(30), Duration::from_secs(60)),
            OutputKind::Diff,
        )?;
        Ok(Self {
            descriptor: descriptor.with_signature(signature(INPUT, WRITE_RESULT, BodyKind::Kept)?),
        })
    }

    async fn run(&self, context: ToolContext<'_>, args: ToolArgs) -> Result<ToolOutcome, Error> {
        let Args { path, content } = parse(&args)?;
        let path = workspace_path(&path)?;
        let step = blocking(&context, NAME, move |workspace| {
            overwrite(workspace, &path, &content)
        })
        .await;
        match unfinished(step, NAME) {
            Ok(written) => {
                let (created, diff) = written?;
                let verb = if created { "created" } else { "wrote" };
                diff_outcome(verb, diff, Meta::default().flag("created", created))
            }
            Err(stopped) => Ok(stopped.into()),
        }
    }
}

impl Tool for WriteTool {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.descriptor
    }

    fn invoke<'a>(
        &'a self,
        context: ToolContext<'a>,
        args: ToolArgs,
    ) -> BoxFuture<'a, Result<ToolOutcome, agent::Error>> {
        Box::pin(async move { finish(self.run(context, args).await) })
    }

    fn prepare<'a>(
        &'a self,
        ports: ToolPorts<'a>,
        args: ToolArgs,
    ) -> BoxFuture<'a, Result<Prepared, agent::Error>> {
        Box::pin(async move {
            let args = relative_path(ports, args).await.map_err(refused)?;
            Ok(Prepared::from(args))
        })
    }

    fn policy_subject(&self, args: &ToolArgs) -> PolicySubject {
        parse::<Args>(args)
            .map_or_else(|_| PolicySubject::opaque(), |args| path_subject(&args.path))
    }
}

impl fmt::Debug for WriteTool {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WriteTool")
            .field("descriptor", &self.descriptor)
            .finish()
    }
}

/// Writes the file; returns whether it is new, and the change.
fn overwrite(
    workspace: &dyn WorkspaceHandle,
    path: &WorkspacePath,
    content: &str,
) -> Result<(bool, StructuredDiff), Error> {
    let existing = workspace.stat(path).map_err(from_folder)?;
    let (created, change, before) = match existing.map(|entry| entry.kind()) {
        None => (true, FileChange::Added, String::new()),
        Some(EntryKind::File | EntryKind::Symlink) => {
            let read = workspace
                .read(path, ReadWindow::head(workspace.limits().max_read_bytes()))
                .map_err(from_folder)?;
            if read.is_truncated() {
                return Err(tools_workspace_err!(
                    TooLarge,
                    "existing file exceeds the read limit"
                ));
            }
            let before = String::from_utf8_lossy(read.bytes()).into_owned();
            (false, FileChange::Modified, before)
        }
        Some(EntryKind::Directory | EntryKind::Other) => {
            return Err(tools_workspace_err!(
                InvalidArguments,
                "path is not a regular file"
            ));
        }
    };
    workspace
        .write(path, content.as_bytes())
        .map_err(from_folder)?;
    Ok((
        created,
        file_diff(slash_path(path), change, &before, content),
    ))
}
