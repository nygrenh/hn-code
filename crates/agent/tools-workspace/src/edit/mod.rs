//! `edit{path, old, new}`: replace one exact, unique occurrence in a text file.
use crate::prelude::*;

use agent::{
    BodyKind, DiffSummary, Effect, FieldType, FieldValue, FileChange, OutputKind, PolicySubject,
    ScriptResult, StructuredDiff, Tool, ToolArgs, ToolContext, ToolDescriptor, ToolOutcome,
    ToolPorts, ToolStatus, Truncation,
};
use base::BoxFuture;
use folder::{ReadWindow, WorkspaceHandle, WorkspacePath};
use serde::Deserialize;
use std::{fmt, time::Duration};

use crate::{
    args::{from_folder, parse, relative_path, slash_path, workspace_path},
    bounded::blocking,
    diff::file_diff,
    registry::{describe, path_subject},
    report::{finish, refused, typed, unfinished},
    shape::{Decl, REQ, signature},
};

const NAME: &str = "edit";
const DESCRIPTION: &str = "Replace text in a workspace file. `old` must occur exactly once in \
    the file; include enough surrounding lines to make it unique. `new` replaces it.";
const SCHEMA: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"File path relative to the workspace root"},"old":{"type":"string","description":"Exact text to replace; must occur once"},"new":{"type":"string","description":"Replacement text"}},"required":["path","old","new"],"additionalProperties":false}"#;

pub(crate) const RESULT: &[Decl] = &[(
    "changed",
    FieldType::Bool,
    REQ,
    "The file's contents changed.",
)];
const INPUT: &[Decl] = &[
    (
        "path",
        FieldType::Text,
        REQ,
        "File path relative to the workspace root.",
    ),
    (
        "old",
        FieldType::Text,
        REQ,
        "Exact text to replace; must occur once.",
    ),
    ("new", FieldType::Text, REQ, "Replacement text."),
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    path: String,
    old: String,
    new: String,
}

/// Edits a file in place; see the crate docs.
pub struct EditTool {
    descriptor: ToolDescriptor,
}

impl EditTool {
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
            descriptor: descriptor.with_signature(signature(INPUT, RESULT, BodyKind::Text)?),
        })
    }

    async fn run(&self, context: ToolContext<'_>, args: ToolArgs) -> Result<ToolOutcome, Error> {
        let Args { path, old, new } = parse(&args)?;
        if old.is_empty() {
            return Err(tools_workspace_err!(
                InvalidArguments,
                "old must not be empty"
            ));
        }
        if old == new {
            return Err(tools_workspace_err!(
                InvalidArguments,
                "old and new are identical"
            ));
        }
        let path = workspace_path(&path)?;
        let step = blocking(&context, NAME, move |workspace| {
            replace(workspace, &path, &old, &new)
        })
        .await;
        match unfinished(step, NAME) {
            Ok(diff) => diff_outcome("edited", diff?),
            Err(stopped) => Ok(stopped.into()),
        }
    }
}

impl Tool for EditTool {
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
    ) -> BoxFuture<'a, Result<ToolArgs, agent::Error>> {
        Box::pin(async move { relative_path(ports, args).await.map_err(refused) })
    }

    fn policy_subject(&self, args: &ToolArgs) -> PolicySubject {
        parse::<Args>(args)
            .map_or_else(|_| PolicySubject::opaque(), |args| path_subject(&args.path))
    }
}

impl fmt::Debug for EditTool {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EditTool")
            .field("descriptor", &self.descriptor)
            .finish()
    }
}

/// An outcome carrying `diff`, summarized for the model.
pub(crate) fn diff_outcome(verb: &str, diff: StructuredDiff) -> Result<ToolOutcome, Error> {
    let summary = DiffSummary::of(&diff);
    let path = diff
        .files
        .first()
        .map_or_else(String::new, |file| file.path.clone());
    let text = format!(
        "{verb} {path}: +{} -{} lines",
        summary.insertions, summary.deletions
    );
    // An identical rewrite has no hunks; a new file counts even when empty.
    let changed = diff
        .files
        .iter()
        .any(|file| !file.hunks.is_empty() || matches!(file.change, FileChange::Added));
    let result = typed(
        ScriptResult::new(Truncation::Complete)
            .with_field("changed", FieldValue::Bool(changed))
            .and_then(|result| result.with_text(text.as_str())),
    )?;
    Ok(ToolOutcome::new(ToolStatus::Ok, text)
        .with_diff(diff)
        .with_result(result))
}

/// Reads a whole text file, refusing one over the read bound.
pub(crate) fn read_text(
    workspace: &dyn WorkspaceHandle,
    path: &WorkspacePath,
) -> Result<String, Error> {
    let read = workspace
        .read(path, ReadWindow::head(workspace.limits().max_read_bytes()))
        .map_err(from_folder)?;
    if read.is_truncated() {
        return Err(tools_workspace_err!(
            TooLarge,
            "file exceeds the read limit"
        ));
    }
    String::from_utf8(read.into_bytes())
        .map_err(|error| tools_workspace_err!(NotText, "file is not UTF-8 text", error))
}

fn replace(
    workspace: &dyn WorkspaceHandle,
    path: &WorkspacePath,
    old: &str,
    new: &str,
) -> Result<StructuredDiff, Error> {
    let before = read_text(workspace, path)?;
    match occurrences(&before, old) {
        0 => return Err(tools_workspace_err!(NoMatch, "old text was not found")),
        1 => {}
        _ => {
            return Err(tools_workspace_err!(
                Ambiguous,
                "old text occurs more than once; include more surrounding text"
            ));
        }
    }
    let after = before.replacen(old, new, 1);
    workspace
        .write(path, after.as_bytes())
        .map_err(from_folder)?;
    Ok(file_diff(
        slash_path(path),
        FileChange::Modified,
        &before,
        &after,
    ))
}

/// Counts occurrences of `needle`, overlapping ones included, stopping at two.
fn occurrences(haystack: &str, needle: &str) -> usize {
    let step = needle.chars().next().map_or(1, char::len_utf8);
    let mut count = 0;
    let mut from = 0;
    while let Some(index) = haystack.get(from..).and_then(|rest| rest.find(needle)) {
        count += 1;
        if count > 1 {
            break;
        }
        from += index + step;
    }
    count
}
