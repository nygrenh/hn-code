//! `search{pattern, path?, path_glob?, literal?, include_ignored?, max_matches?, count_only?}`:
//! a bounded in-process walk and line match, or a line match of one named file.
use crate::prelude::*;

use agent::{
    BodyKind, Effect, MAX_RESULT_LIST_ITEMS, OutputKind, Prepared, Tool, ToolArgs, ToolContext,
    ToolDescriptor, ToolOutcome, ToolPorts,
};
use base::BoxFuture;
use folder::WorkspacePath;
use serde::Deserialize;
use std::{fmt, time::Duration};

use crate::{
    args::{parse, relative_path, workspace_path},
    bounded::{Stop, blocking},
    glob,
    registry::describe,
    report::{Meta, finish, refused, text, unfinished},
    shape::{Decl, OPT, REQ, Record, Ty, signature},
    walk::{is_file, walk},
};
use scan::{Keep, Search, compile};

mod scan;

const NAME: &str = "search";
const DESCRIPTION: &str = "Search the workspace's text files line by line. `pattern` is a \
    regular expression, or plain text when `literal` is true. `path_glob` limits the files: \
    `*` and `?` match within a path segment, `**` spans segments, and a glob without `/` \
    matches file names. `path` searches only that folder or file; `path_glob` still matches \
    paths from the root. Files that git ignores are left out unless `include_ignored` is true or \
    `path` names an ignored folder. A file named by `path` is always searched. Scripts must check `truncated`: at `match_limit` raise \
    `max_matches` or narrow the search; at `walk_limit` the project was not walked to its end, \
    and only `path` helps; at `size_limit` or `file_limit` narrow the search. Files over 1 MiB \
    and binary files are skipped and counted in `skipped`.";
const SCHEMA: &str = r#"{"type":"object","properties":{"pattern":{"type":"string","description":"Regular expression, or text when literal is true"},"path":{"type":"string","description":"Only to search one folder or file: its path relative to the workspace root. Leave out otherwise"},"path_glob":{"type":"string","description":"Glob over paths relative to the workspace root"},"literal":{"type":"boolean","default":false},"include_ignored":{"type":"boolean","default":false,"description":"Also search files that git ignores, such as build output"},"max_matches":{"type":"integer","minimum":1,"maximum":5000,"default":200,"description":"Normally left out; raise it only after `reason` was match_limit"},"count_only":{"type":"boolean","default":false,"description":"Normally left out; true counts all matches and returns no lines; not with max_matches"}},"required":["pattern"],"additionalProperties":false}"#;

/// Matches returned unless the call sets `max_matches`.
const DEFAULT_MATCHES: usize = 200;
/// Largest `max_matches`: what one list of a result holds.
const MAX_MATCHES: usize = MAX_RESULT_LIST_ITEMS;

const INPUT: &[Decl] = &[
    (
        "pattern",
        Ty::Text,
        REQ,
        "Regular expression, or text when literal is true.",
    ),
    (
        "path",
        Ty::Text,
        OPT,
        "Folder or file to search, relative to the workspace root.",
    ),
    (
        "path_glob",
        Ty::Text,
        OPT,
        "Glob over paths relative to the workspace root.",
    ),
    ("literal", Ty::Bool, OPT, "Treat pattern as plain text."),
    (
        "include_ignored",
        Ty::Bool,
        OPT,
        "Also search files that git ignores.",
    ),
    (
        "max_matches",
        Ty::Int,
        OPT,
        "Most matches to return; default 200.",
    ),
    (
        "count_only",
        Ty::Bool,
        OPT,
        "Count all matches without returning lines.",
    ),
];
const MATCH: Record = Record {
    name: "match",
    fields: &[
        ("path", Ty::Text, REQ, ""),
        ("line", Ty::Int, REQ, "from 1"),
        ("text", Ty::Text, REQ, "the line, at most 1000 bytes of it"),
    ],
};
const COUNT: Record = Record {
    name: "count",
    fields: &[("path", Ty::Text, REQ, ""), ("count", Ty::Int, REQ, "")],
};
const OUTPUT: &[Decl] = &[
    (
        "matches",
        Ty::Records(&MATCH),
        REQ,
        "matching lines; empty with count_only",
    ),
    (
        "total",
        Ty::Int,
        OPT,
        "all matching lines; None when not all were counted",
    ),
    (
        "counts",
        Ty::Records(&COUNT),
        REQ,
        "per file: lines in matches, or with count_only all matching lines",
    ),
    (
        "skipped",
        Ty::Int,
        REQ,
        "large, binary or unreadable files not searched",
    ),
    (
        "cut_lines",
        Ty::Int,
        REQ,
        "matches whose text was cut; read_file has the whole line",
    ),
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    pattern: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    path_glob: Option<String>,
    #[serde(default)]
    literal: bool,
    #[serde(default)]
    include_ignored: bool,
    #[serde(default)]
    max_matches: Option<usize>,
    #[serde(default)]
    count_only: bool,
}

/// Searches workspace files; see the crate docs.
pub struct SearchTool {
    descriptor: ToolDescriptor,
}

impl SearchTool {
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
            path_glob,
            literal,
            include_ignored,
            max_matches,
            count_only,
        } = parse(&args)?;
        let keep = keep(max_matches, count_only)?;
        let matcher = compile(&pattern, literal)?;
        if path_glob
            .as_ref()
            .is_some_and(|glob| glob.len() > glob::MAX_GLOB_BYTES)
        {
            return Err(tools_workspace_err!(
                InvalidArguments,
                "path_glob is too long"
            ));
        }
        let start = path
            .as_deref()
            .map_or_else(|| Ok(WorkspacePath::root()), workspace_path)?;
        let stop = Stop::of(&context);
        let step = blocking(&context, NAME, move |workspace| {
            let search = Search {
                workspace,
                matcher: &matcher,
                keep,
                stop: &stop,
            };
            if is_file(workspace, &start)? {
                return search.named(&start);
            }
            let listing = walk(workspace, &start, include_ignored)?;
            search.walked(&listing, path_glob.as_deref())
        })
        .await;
        let found = match unfinished(step, NAME) {
            Ok(found) => found?,
            Err(stopped) => return Ok(stopped.into()),
        };
        let header = found.header();
        let meta = Meta::default()
            .truncated(found.reason())
            .cut_fields(found.uncounted_files.then_some("file_limit"))
            .noted((found.cut_lines > 0).then_some("line_limit"))
            .maybe_int("total", found.total())
            .int("skipped", found.skipped as u64)
            .int("cut_lines", found.cut_lines)
            .records("matches", found.matches)
            .records("counts", found.counts);
        text(&context, NAME, &header, found.lines.join("\n"), meta).await
    }
}

impl Tool for SearchTool {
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

impl fmt::Debug for SearchTool {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SearchTool")
            .field("descriptor", &self.descriptor)
            .finish()
    }
}

/// What the arguments ask to keep of the matches.
fn keep(max_matches: Option<usize>, count_only: bool) -> Result<Keep, Error> {
    match max_matches {
        Some(_) if count_only => Err(tools_workspace_err!(
            InvalidArguments,
            "count_only counts every match; leave out max_matches"
        )),
        None if count_only => Ok(Keep::Count),
        Some(limit) if !(1..=MAX_MATCHES).contains(&limit) => {
            let message = format!("max_matches must be 1 to {MAX_MATCHES}");
            Err(tools_workspace_err!(InvalidArguments, message))
        }
        limit => Ok(Keep::Lines(limit.unwrap_or(DEFAULT_MATCHES))),
    }
}

#[cfg(test)]
mod tests;
