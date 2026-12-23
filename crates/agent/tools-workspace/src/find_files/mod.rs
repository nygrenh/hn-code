//! `find_files{pattern?, path?, include_ignored?}`: the project's file paths, by glob.
use crate::prelude::*;

use agent::{
    BodyKind, Effect, FieldType, OutputKind, Tool, ToolArgs, ToolContext, ToolDescriptor,
    ToolOutcome, ToolPorts, Truncation,
};
use base::BoxFuture;
use folder::{Listing, WorkspacePath};
use serde::Deserialize;
use std::{fmt, time::Duration};

use crate::{
    args::{parse, relative_path, workspace_path},
    bounded::{Stop, blocking},
    glob::MAX_GLOB_BYTES,
    registry::describe,
    report::{Meta, finish, refused, text, unfinished},
    shape::{Decl, OPT, REQ, signature},
    walk::{MAX_WALK_ENTRIES, WALK_CUT, files, walk},
};

const NAME: &str = "find_files";
const DESCRIPTION: &str = "List the workspace's files, one path per line, sorted. `pattern` is a \
    glob over paths from the workspace root: `*` and `?` match within a path segment, `**` spans \
    segments, and a glob without `/` matches file names. Without `pattern` every file is listed. \
    `path` lists only that folder; `pattern` still matches paths from the workspace root. Files \
    that git ignores are left out unless `include_ignored` is true or `path` names an ignored \
    folder. Symlinks are left out. Results are bounded by a file limit and a file-walk limit; \
    when the result is truncated, files were left out, so set `path` or narrow `pattern`. \
    Scripts must check `truncated`.";
const SCHEMA: &str = r#"{"type":"object","properties":{"pattern":{"type":"string","description":"Glob over paths relative to the workspace root; all files when missing"},"path":{"type":"string","description":"Folder to list, relative to the workspace root"},"include_ignored":{"type":"boolean","default":false,"description":"Also list files that git ignores, such as build output"}},"required":[],"additionalProperties":false}"#;

/// Paths reported at most.
const MAX_FILES: usize = 1000;
/// Advice sent with every truncated result.
const NARROWING: &str = "set path to a subfolder or make pattern more specific";

const INPUT: &[Decl] = &[
    (
        "pattern",
        FieldType::Text,
        OPT,
        "Glob over paths relative to the workspace root; all files when missing.",
    ),
    (
        "path",
        FieldType::Text,
        OPT,
        "Folder to list, relative to the workspace root.",
    ),
    (
        "include_ignored",
        FieldType::Bool,
        OPT,
        "Also list files that git ignores.",
    ),
];
const OUTPUT: &[Decl] = &[
    ("files", FieldType::Int, REQ, "Files returned."),
    (
        "file_limit",
        FieldType::Int,
        REQ,
        "Most files one call returns.",
    ),
    (
        "walk_limit",
        FieldType::Int,
        REQ,
        "Most entries one call walks.",
    ),
    (
        "reason",
        FieldType::Text,
        OPT,
        "Why truncated: file_limit, walk_limit or stopped.",
    ),
    (
        "suggestion",
        FieldType::Text,
        OPT,
        "How to narrow the next call.",
    ),
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    #[serde(default)]
    pattern: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    include_ignored: bool,
}

/// Lists workspace files; see the crate docs.
pub struct FindFilesTool {
    descriptor: ToolDescriptor,
}

impl FindFilesTool {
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
            Effect::ReadWorkspace.into(),
            (Duration::from_secs(30), Duration::from_secs(120)),
            OutputKind::Text,
        )?;
        Ok(Self {
            descriptor: descriptor.with_signature(signature(INPUT, OUTPUT, BodyKind::Text)?),
        })
    }

    async fn run(&self, context: ToolContext<'_>, args: ToolArgs) -> Result<ToolOutcome, Error> {
        let Args {
            pattern,
            path,
            include_ignored,
        } = parse(&args)?;
        if pattern
            .as_ref()
            .is_some_and(|glob| glob.is_empty() || glob.len() > MAX_GLOB_BYTES)
        {
            return Err(tools_workspace_err!(
                InvalidArguments,
                "pattern must be 1 to 1024 bytes"
            ));
        }
        let start = path
            .as_deref()
            .map_or_else(|| Ok(WorkspacePath::root()), workspace_path)?;
        let stop = Stop::of(&context);
        let step = blocking(&context, NAME, move |workspace| {
            let listing = walk(workspace, &start, include_ignored)?;
            Ok(collect(&listing, pattern.as_deref(), &stop))
        })
        .await;
        let found = match unfinished(step, NAME) {
            Ok(found) => found?,
            Err(stopped) => return Ok(stopped.into()),
        };
        let reason = found.cut.map(Cut::reason);
        let truncation = if reason.is_some() {
            Truncation::Truncated
        } else {
            Truncation::Complete
        };
        let meta = Meta::default()
            .int("files", found.paths.len() as u64)
            .int("file_limit", MAX_FILES as u64)
            .int("walk_limit", MAX_WALK_ENTRIES as u64)
            .maybe_label("reason", reason)
            .maybe_label("suggestion", reason.map(|_| NARROWING));
        text(
            &context,
            NAME,
            &found.header(),
            found.paths.join("\n"),
            truncation,
            meta,
        )
        .await
    }
}

impl Tool for FindFilesTool {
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
}

impl fmt::Debug for FindFilesTool {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FindFilesTool")
            .field("descriptor", &self.descriptor)
            .finish()
    }
}

/// What left files out.
#[derive(Clone, Copy)]
enum Cut {
    Files,
    Walk,
    Stopped,
}

impl Cut {
    const fn reason(self) -> &'static str {
        match self {
            Self::Files => "file_limit",
            Self::Walk => "walk_limit",
            Self::Stopped => "stopped",
        }
    }
}

struct Found {
    paths: Vec<String>,
    cut: Option<Cut>,
}

impl Found {
    fn header(&self) -> String {
        let count = self.paths.len();
        let cut = match self.cut {
            None => return format!("{count} files"),
            Some(Cut::Files) => {
                format!("truncated at the {MAX_FILES}-file limit, more files exist")
            }
            Some(Cut::Walk) => format!("{WALK_CUT}, later files are missing"),
            Some(Cut::Stopped) => "truncated: stopped early by the deadline or a stop".to_owned(),
        };
        format!("{count} files; {cut}; to continue, {NARROWING}")
    }
}

fn collect(listing: &Listing, pattern: Option<&str>, stop: &Stop) -> Found {
    let mut cut = listing.is_truncated().then_some(Cut::Walk);
    let mut paths = Vec::new();
    for (_, path) in files(listing, pattern) {
        if stop.reached() {
            cut = Some(Cut::Stopped);
            break;
        }
        paths.push(path);
    }
    // Sort before cutting, so the limit always keeps the same files.
    paths.sort_unstable();
    if paths.len() > MAX_FILES {
        paths.truncate(MAX_FILES);
        cut = Some(Cut::Files);
    }
    Found { paths, cut }
}
