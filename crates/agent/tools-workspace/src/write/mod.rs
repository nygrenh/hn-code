//! `write{path, content}`: create or replace a whole file.
use crate::prelude::*;

use agent::{
    BodyKind, Effect, FileChange, OutputKind, PolicySubject, Prepared, Sighting, Standing,
    StructuredDiff, Tool, ToolArgs, ToolContext, ToolDescriptor, ToolOutcome, ToolPorts,
    re_exports::BlobDigest,
};
use base::BoxFuture;
use folder::{WorkspaceHandle, WorkspacePath};
use serde::{Deserialize, Serialize};
use std::{fmt, path::Path, time::Duration};

use crate::{
    args::{from_folder, named_path, parse, slash_path, workspace_path, written},
    bounded::{blocking, check},
    diff::file_diff,
    edit::{WRITE_RESULT, diff_outcome},
    registry::{describe, path_subject},
    report::{Meta, finish, refused, unfinished},
    seen::{known_as, note},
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

const MIB: u64 = 1024 * 1024;

/// What the model may say.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    path: String,
    content: String,
}

/// What [`WriteTool::prepare`] makes of it, and what is recorded, approved and run.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Planned {
    path: String,
    /// Digest of the content that the write replaces; null for a new file, never left out.
    #[serde(deserialize_with = "Option::deserialize")]
    base: Option<String>,
    content: String,
}

/// The file before a write.
struct Current {
    text: String,
    version: BlobDigest,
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
        let planned: Planned = parse(&args)?;
        let path = workspace_path(&planned.path)?;
        let target = path.clone();
        let step = blocking(&context, NAME, move |workspace| {
            overwrite(workspace, &target, &planned)
        })
        .await;
        match unfinished(step, NAME) {
            Ok(written) => {
                let (created, diff, real, version) = written?;
                note(&context, &real, Sighting::Whole(version));
                let verb = if created { "created" } else { "wrote" };
                diff_outcome(verb, diff, Meta::default().flag("created", created))
            }
            Err(stopped) => {
                // The write may still land.
                note(&context, &path, Sighting::Part(None));
                Ok(stopped.into())
            }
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
        Box::pin(async move { plan(ports, args).await.map_err(refused) })
    }

    fn policy_subject(&self, args: &ToolArgs) -> PolicySubject {
        named_path(args).map_or_else(PolicySubject::opaque, |path| path_subject(&path))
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

/// Compares the file with what the conversation last saw of it, and works out the change.
async fn plan(ports: ToolPorts<'_>, args: ToolArgs) -> Result<Prepared, Error> {
    let Args { path, content } = parse(&args)?;
    let (path, real, current, diff, content) = check(&ports, "plan-write", move |workspace| {
        let path = workspace.locate(Path::new(&path)).map_err(from_folder)?;
        fits(&path, &content, workspace.limits().max_write_bytes())?;
        let current = current(workspace, &path)?;
        let diff = change(&path, current.as_ref(), &content);
        let current = current.map(|current| current.version);
        Ok((
            path.clone(),
            known_as(workspace, &path),
            current,
            diff,
            content,
        ))
    })
    .await?;
    // A file that is gone has no text that this write could undo.
    if let (Some(ledger), Some(current)) = (ports.ledger, &current) {
        refuse_unseen(&path, ledger.compare(&real, current))?;
    }
    let args = written(&Planned {
        path: slash_path(&path),
        base: current.map(|current| current.to_string()),
        content,
    })?;
    Ok(Prepared {
        args,
        diff: Some(diff),
    })
}

/// Refuses to replace content that the conversation has not seen but may think it has.
fn refuse_unseen(path: &WorkspacePath, standing: Standing) -> Result<(), Error> {
    let path = slash_path(path);
    let message = match standing {
        Standing::Unseen | Standing::Current => return Ok(()),
        Standing::Changed => format!(
            "'{path}' changed after it was last read in this conversation. Read the whole file \
             again, redo your change and write again."
        ),
        Standing::Unknown => format!(
            "'{path}' may have changed: which version of it this conversation saw is not known. \
             Read the whole file again, redo your change and write again."
        ),
    };
    Err(tools_workspace_err!(Changed, message))
}

fn fits(path: &WorkspacePath, content: &str, limit: u64) -> Result<(), Error> {
    let size = content.len() as u64;
    if size <= limit {
        return Ok(());
    }
    let message = format!(
        "the text for '{}' is {} MiB; the limit is {} MiB.",
        slash_path(path),
        size.div_ceil(MIB),
        limit.div_ceil(MIB)
    );
    Err(tools_workspace_err!(TooLarge, message))
}

/// The file at `path` now; `None` when it does not exist.
fn current(
    workspace: &dyn WorkspaceHandle,
    path: &WorkspacePath,
) -> Result<Option<Current>, Error> {
    let read = match workspace.read_whole(path, workspace.limits().max_read_bytes()) {
        Ok(read) => read,
        Err(error) if error.kind() == folder::ErrorKind::NotFound => return Ok(None),
        Err(error) if matches!(error.kind(), folder::ErrorKind::TooLarge { .. }) => {
            return Err(error_base::translate(
                error,
                ErrorKind::TooLarge,
                "existing file exceeds the read limit",
            ));
        }
        Err(error) => return Err(from_folder(error)),
    };
    Ok(Some(Current {
        text: String::from_utf8_lossy(read.bytes()).into_owned(),
        version: BlobDigest::of(read.bytes()),
    }))
}

fn change(path: &WorkspacePath, current: Option<&Current>, content: &str) -> StructuredDiff {
    let (change, before) = match current {
        Some(current) => (FileChange::Modified, current.text.as_str()),
        None => (FileChange::Added, ""),
    };
    file_diff(slash_path(path), change, before, content)
}

/// Writes the file if it still is what `planned` replaces. The caller holds the folder lock,
/// so only another program can come in between. Returns whether the file is new, the change,
/// the file without links in its path and the new version.
fn overwrite(
    workspace: &dyn WorkspaceHandle,
    path: &WorkspacePath,
    planned: &Planned,
) -> Result<(bool, StructuredDiff, WorkspacePath, BlobDigest), Error> {
    let current = current(workspace, path)?;
    let present = current.as_ref().map(|current| current.version.to_string());
    if present != planned.base {
        let message = format!(
            "'{}' changed after this write was checked. Read it again, redo your change and \
             write again.",
            slash_path(path)
        );
        return Err(tools_workspace_err!(Changed, message));
    }
    let content = planned.content.as_bytes();
    workspace.write(path, content).map_err(from_folder)?;
    let diff = change(path, current.as_ref(), &planned.content);
    let version = BlobDigest::of(content);
    Ok((current.is_none(), diff, known_as(workspace, path), version))
}
