//! `edit{path, old, new}`: replace one exact, unique occurrence in a text file.
use crate::prelude::*;

use agent::{
    BodyKind, DiffSummary, Effect, FileChange, LineOp, MAX_RESULT_LIST_ITEMS, OutputKind,
    PolicySubject, Prepared, Records, Sighting, StructuredDiff, Tool, ToolArgs, ToolContext,
    ToolDescriptor, ToolOutcome, ToolPorts, ToolStatus, re_exports::BlobDigest,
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
    report::{Meta, finish, int, push, refused, typed, unfinished},
    seen::{known_as, note},
    shape::{Decl, REQ, Record, Ty, signature},
};

mod closest;

const NAME: &str = "edit";
const DESCRIPTION: &str = "Replace text in a workspace file. `old` must occur exactly once in \
    the file; include enough surrounding lines to make it unique. `new` replaces it.";
const SCHEMA: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"File path relative to the workspace root"},"old":{"type":"string","description":"Exact text to replace; must occur once"},"new":{"type":"string","description":"Replacement text"}},"required":["path","old","new"],"additionalProperties":false}"#;

const CHANGE: Record = Record {
    name: "change",
    fields: &[
        (
            "line",
            Ty::Int,
            REQ,
            "first line of the change in the file now",
        ),
        ("added", Ty::Int, REQ, "lines"),
        ("removed", Ty::Int, REQ, "lines"),
    ],
};
const PATH: Decl = ("path", Ty::Text, REQ, "");
const ADDED: Decl = ("added", Ty::Int, REQ, "lines");
const REMOVED: Decl = ("removed", Ty::Int, REQ, "lines");
const CHANGES: Decl = ("changes", Ty::Records(&CHANGE), REQ, "");
const RESULT: &[Decl] = &[PATH, ADDED, REMOVED, CHANGES];
/// What `write` returns: the same, and whether the file is new.
pub(crate) const WRITE_RESULT: &[Decl] = &[
    PATH,
    ("created", Ty::Bool, REQ, "the file did not exist before"),
    ADDED,
    REMOVED,
    CHANGES,
];
const INPUT: &[Decl] = &[
    (
        "path",
        Ty::Text,
        REQ,
        "File path relative to the workspace root.",
    ),
    (
        "old",
        Ty::Text,
        REQ,
        "Exact text to replace; must occur once.",
    ),
    ("new", Ty::Text, REQ, "Replacement text."),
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
            descriptor: descriptor.with_signature(signature(INPUT, RESULT, BodyKind::Kept)?),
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
        let edited = path.clone();
        let step = blocking(&context, NAME, move |workspace| {
            replace(workspace, &edited, &old, &new)
        })
        .await;
        match unfinished(step, NAME) {
            Ok(done) => {
                let (diff, real, sighting) = done?;
                note(&context, &real, sighting);
                diff_outcome("edited", diff, Meta::default())
            }
            Err(stopped) => {
                // The edit may still land.
                note(&context, &path, Sighting::Part(None));
                Ok(stopped.into())
            }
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

impl fmt::Debug for EditTool {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EditTool")
            .field("descriptor", &self.descriptor)
            .finish()
    }
}

/// An outcome carrying `diff`, summarized for the model; `meta` has the tool's own fields.
pub(crate) fn diff_outcome(
    verb: &str,
    diff: StructuredDiff,
    meta: Meta,
) -> Result<ToolOutcome, Error> {
    let summary = DiffSummary::of(&diff);
    let path = diff
        .files
        .first()
        .map_or_else(String::new, |file| file.path.clone());
    let text = format!(
        "{verb} {path}: +{} -{} lines",
        summary.insertions, summary.deletions
    );
    let (changes, cut) = changes(&diff)?;
    let result = meta
        .cut_fields(cut.then_some("change_limit"))
        .text("path", &path)
        .int("added", summary.insertions.into())
        .int("removed", summary.deletions.into())
        .records("changes", changes)
        .build()?;
    let result = typed(result.with_text(text.as_str()))?;
    Ok(ToolOutcome::new(ToolStatus::Ok, text)
        .with_diff(diff)
        .with_result(result))
}

/// Each run of changed lines, and whether the list was full before the last one.
fn changes(diff: &StructuredDiff) -> Result<(Records, bool), Error> {
    let mut changes = CHANGE.list();
    for hunk in diff.files.iter().flat_map(|file| &file.hunks) {
        let mut line = u64::from(hunk.new_start);
        for run in hunk
            .lines
            .chunk_by(|a, b| (a.op == LineOp::Context) == (b.op == LineOp::Context))
        {
            let count = |op| run.iter().filter(|line| line.op == op).count() as u64;
            let (added, removed) = (count(LineOp::Insert), count(LineOp::Delete));
            if added + removed > 0 {
                if changes.len() == MAX_RESULT_LIST_ITEMS {
                    return Ok((changes, true));
                }
                push(&mut changes, vec![int(line), int(added), int(removed)])?;
            }
            line += count(LineOp::Context) + added;
        }
    }
    Ok((changes, false))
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

/// Replaces the one place that holds `old`; returns the change and what is then known of
/// which file.
fn replace(
    workspace: &dyn WorkspaceHandle,
    path: &WorkspacePath,
    old: &str,
    new: &str,
) -> Result<(StructuredDiff, WorkspacePath, Sighting), Error> {
    let before = read_text(workspace, path)?;
    match occurrences(&before, old) {
        0 => {
            let near = closest::explain(&slash_path(path), &before, old);
            let message = near.unwrap_or_else(|| "old text was not found".to_owned());
            return Err(tools_workspace_err!(NoMatch, message));
        }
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
    let diff = file_diff(slash_path(path), FileChange::Modified, &before, &after);
    let sighting = Sighting::Edit {
        from: BlobDigest::of(before.as_bytes()),
        to: BlobDigest::of(after.as_bytes()),
    };
    Ok((diff, known_as(workspace, path), sighting))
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
