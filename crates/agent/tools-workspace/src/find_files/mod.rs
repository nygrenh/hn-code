//! `find_files{pattern?, path?, include_ignored?, sort?}`: the project's files, by glob.
use crate::prelude::*;

use agent::{
    BodyKind, Effect, FieldValue, MAX_RESULT_LIST_ITEMS, OutputKind, Prepared, Records, Tool,
    ToolArgs, ToolContext, ToolDescriptor, ToolOutcome, ToolPorts,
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
    report::{Meta, finish, int, push, refused, text, unfinished},
    shape::{Decl, MAX_LIST_BYTES, OPT, REQ, Record, Ty, signature},
    walk::{WALK_CUT, files, walk},
};

const NAME: &str = "find_files";
const DESCRIPTION: &str = "List the workspace's files. `pattern` is a glob over paths from the \
    workspace root: `*` and `?` match within a path segment, `**` spans segments, and a glob \
    without `/` matches file names. With `path`, `pattern` still matches paths from the workspace \
    root. Files that git ignores are left out unless `include_ignored` is true or `path` names an \
    ignored folder. Symlinks are left out. Scripts must check `truncated`: at `walk_limit` or \
    `stopped` any file can be missing, and only `path` helps; at `file_limit` or `size_limit` the \
    end of the list is missing: set `path` or narrow `pattern`.";
const SCHEMA: &str = r#"{"type":"object","properties":{"pattern":{"type":"string","description":"Glob; all files when missing"},"path":{"type":"string","description":"Only to list one folder: its path relative to the workspace root. Leave out otherwise"},"include_ignored":{"type":"boolean","default":false,"description":"Also list files that git ignores, such as build output"},"sort":{"type":"string","enum":["path","size"],"default":"path","description":"\"size\" lists the largest first"}},"required":[],"additionalProperties":false}"#;

/// Paths reported at most.
const MAX_FILES: usize = MAX_RESULT_LIST_ITEMS;

const INPUT: &[Decl] = &[
    (
        "pattern",
        Ty::Text,
        OPT,
        "Glob over paths relative to the workspace root; all files when missing.",
    ),
    (
        "path",
        Ty::Text,
        OPT,
        "Folder to list, relative to the workspace root.",
    ),
    (
        "include_ignored",
        Ty::Bool,
        OPT,
        "Also list files that git ignores.",
    ),
    (
        "sort",
        Ty::Text,
        OPT,
        "Order: \"path\" (default), or \"size\" with the largest first.",
    ),
];
const FILE: Record = Record {
    name: "file",
    fields: &[("path", Ty::Text, REQ, ""), ("size", Ty::Int, REQ, "bytes")],
};
const OUTPUT: &[Decl] = &[("files", Ty::Records(&FILE), REQ, "")];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    #[serde(default)]
    pattern: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    include_ignored: bool,
    #[serde(default)]
    sort: Sort,
}

/// The order of the list; the limits cut its end.
#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Sort {
    #[default]
    Path,
    /// Largest first, ties by path.
    Size,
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
            descriptor: descriptor.with_signature(signature(INPUT, OUTPUT, BodyKind::Kept)?),
        })
    }

    async fn run(&self, context: ToolContext<'_>, args: ToolArgs) -> Result<ToolOutcome, Error> {
        let Args {
            pattern,
            path,
            include_ignored,
            sort,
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
            collect(&listing, pattern.as_deref(), sort, &stop)
        })
        .await;
        let found = match unfinished(step, NAME) {
            Ok(found) => found?,
            Err(stopped) => return Ok(stopped.into()),
        };
        let header = found.header();
        let meta = Meta::default()
            .truncated(found.cut.map(Cut::reason))
            .records("files", found.files);
        text(&context, NAME, &header, found.paths.join("\n"), meta).await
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
    ) -> BoxFuture<'a, Result<Prepared, agent::Error>> {
        Box::pin(async move {
            let args = relative_path(ports, args).await.map_err(refused)?;
            Ok(Prepared::from(args))
        })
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
    Size,
    Walk,
    Stopped,
}

impl Cut {
    const fn reason(self) -> &'static str {
        match self {
            Self::Files => "file_limit",
            Self::Size => "size_limit",
            Self::Walk => "walk_limit",
            Self::Stopped => "stopped",
        }
    }

    /// How the next call gets the files this one left out.
    const fn advice(self) -> &'static str {
        match self {
            Self::Files | Self::Size => "set path to a subfolder or make pattern more specific",
            // `pattern` applies after the walk.
            Self::Walk | Self::Stopped => "set path to a subfolder",
        }
    }
}

struct Found {
    paths: Vec<String>,
    files: Records,
    sort: Sort,
    cut: Option<Cut>,
}

impl Found {
    fn header(&self) -> String {
        let count = self.paths.len();
        let Some(cut) = self.cut else {
            return format!("{count} files");
        };
        let said = match cut {
            Cut::Files => format!("truncated at the {MAX_FILES}-file limit"),
            Cut::Size => "truncated at the size limit of a result".to_owned(),
            Cut::Walk => WALK_CUT.to_owned(),
            Cut::Stopped => "truncated: stopped early by the deadline or a stop".to_owned(),
        };
        let missing = match (cut, self.sort) {
            (Cut::Files | Cut::Size, Sort::Path) => "more files exist",
            (Cut::Files | Cut::Size, Sort::Size) => "more files exist, none of them larger",
            (Cut::Walk | Cut::Stopped, Sort::Path) => "later files are missing",
            (Cut::Walk | Cut::Stopped, Sort::Size) => "larger files may be missing",
        };
        format!(
            "{count} files; {said}, {missing}; to continue, {}",
            cut.advice()
        )
    }
}

fn collect(
    listing: &Listing,
    pattern: Option<&str>,
    sort: Sort,
    stop: &Stop,
) -> Result<Found, Error> {
    let mut cut = listing.is_truncated().then_some(Cut::Walk);
    let mut found = Vec::new();
    for (entry, path) in files(listing, pattern) {
        if stop.reached() {
            cut = Some(Cut::Stopped);
            break;
        }
        found.push((path, entry.size()));
    }
    // Sort before cutting, so the limits always keep the same files.
    match sort {
        Sort::Path => found.sort_unstable(),
        Sort::Size => found.sort_unstable_by(|(left, small), (right, large)| {
            large.cmp(small).then_with(|| left.cmp(right))
        }),
    }
    let (mut paths, mut files, mut bytes) = (Vec::new(), FILE.list(), 0);
    for (path, size) in found {
        let row = vec![FieldValue::Text(path.clone()), int(size)];
        bytes += row.iter().map(FieldValue::bytes).sum::<usize>();
        if paths.len() == MAX_FILES || bytes > MAX_LIST_BYTES {
            // A cut walk is the reason to name: then only `path` finds the rest.
            cut.get_or_insert(if paths.len() == MAX_FILES {
                Cut::Files
            } else {
                Cut::Size
            });
            break;
        }
        push(&mut files, row)?;
        paths.push(path);
    }
    Ok(Found {
        paths,
        files,
        sort,
        cut,
    })
}
