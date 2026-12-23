//! `search{pattern, path_glob?, literal?, include_ignored?, max_matches?, count_only?}`: a bounded
//! in-process walk and line match.
use crate::prelude::*;

use agent::{
    BodyKind, Effect, FieldType, OutputKind, Tool, ToolArgs, ToolContext, ToolDescriptor,
    ToolOutcome, Truncation,
};
use base::BoxFuture;
use folder::WorkspacePath;
use serde::Deserialize;
use std::{fmt, time::Duration};

use crate::{
    args::parse,
    bounded::{Stop, blocking},
    glob,
    registry::describe,
    report::{Meta, finish, text, unfinished},
    shape::{Decl, OPT, REQ, signature},
    walk::{MAX_WALK_ENTRIES, walk},
};
use scan::{Keep, compile, scan};

mod scan;

const NAME: &str = "search";
const DESCRIPTION: &str = "Search the workspace's text files line by line. `pattern` is a \
    regular expression, or plain text when `literal` is true. `path_glob` limits the files: \
    `*` and `?` match within a path segment, `**` spans segments, and a glob without `/` \
    matches file names. Files that git ignores are left out unless `include_ignored` is true. \
    Results are bounded by a match limit and a file-walk limit; when the \
    result is truncated, matches were left out, so narrow `path_glob` or `pattern`. Scripts must \
    check `truncated`. Files over 1 MiB and binary files are skipped and counted in `skipped`.";
const SCHEMA: &str = r#"{"type":"object","properties":{"pattern":{"type":"string","description":"Regular expression, or text when literal is true"},"path_glob":{"type":"string","description":"Glob over paths relative to the workspace root"},"literal":{"type":"boolean","default":false},"include_ignored":{"type":"boolean","default":false,"description":"Also search files that git ignores, such as build output"},"max_matches":{"type":"integer","minimum":1,"maximum":5000,"default":200,"description":"Normally left out; raise it only after `reason` was match_limit"},"count_only":{"type":"boolean","default":false,"description":"Normally left out; true counts all matches and returns no text; not with max_matches"}},"required":["pattern"],"additionalProperties":false}"#;

/// Matches returned unless the call sets `max_matches`.
const DEFAULT_MATCHES: usize = 200;
/// Largest `max_matches`; the text of that many usual lines stays below the 8 MiB a script gets.
const MAX_MATCHES: usize = 5000;
/// Advice sent with every truncated result.
const NARROWING: &str =
    "narrow path_glob to fewer directories or file types, or make pattern more specific";

const INPUT: &[Decl] = &[
    (
        "pattern",
        FieldType::Text,
        REQ,
        "Regular expression, or text when literal is true.",
    ),
    (
        "path_glob",
        FieldType::Text,
        OPT,
        "Glob over paths relative to the workspace root.",
    ),
    (
        "literal",
        FieldType::Bool,
        OPT,
        "Treat pattern as plain text.",
    ),
    (
        "include_ignored",
        FieldType::Bool,
        OPT,
        "Also search files that git ignores.",
    ),
    (
        "max_matches",
        FieldType::Int,
        OPT,
        "Most matches to return; default 200.",
    ),
    (
        "count_only",
        FieldType::Bool,
        OPT,
        "Count all matches without returning text.",
    ),
];
const OUTPUT: &[Decl] = &[
    (
        "matches",
        FieldType::Int,
        REQ,
        "Matching lines returned or counted.",
    ),
    ("files", FieldType::Int, REQ, "Files with a match."),
    (
        "skipped",
        FieldType::Int,
        REQ,
        "Large, binary or unreadable files not searched.",
    ),
    (
        "match_limit",
        FieldType::Int,
        OPT,
        "Most matches to return; None with count_only.",
    ),
    (
        "walk_limit",
        FieldType::Int,
        REQ,
        "Most entries one search walks.",
    ),
    (
        "reason",
        FieldType::Text,
        OPT,
        "Why truncated: match_limit, walk_limit or stopped.",
    ),
    (
        "suggestion",
        FieldType::Text,
        OPT,
        "How to narrow the next search.",
    ),
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    pattern: String,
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
            descriptor: descriptor.with_signature(signature(INPUT, OUTPUT, BodyKind::Text)?),
        })
    }

    async fn run(&self, context: ToolContext<'_>, args: ToolArgs) -> Result<ToolOutcome, Error> {
        let Args {
            pattern,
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
        let stop = Stop::of(&context);
        let step = blocking(&context, NAME, move |workspace| {
            let listing = walk(workspace, &WorkspacePath::root(), include_ignored)?;
            Ok(scan(
                workspace,
                &listing,
                &matcher,
                path_glob.as_deref(),
                keep,
                &stop,
            ))
        })
        .await;
        let found = match unfinished(step, NAME) {
            Ok(found) => found?,
            Err(stopped) => return Ok(stopped.into()),
        };
        let reason = found.reason();
        let truncation = if reason.is_some() {
            Truncation::Truncated
        } else {
            Truncation::Complete
        };
        let meta = Meta::default()
            .int("matches", found.matches)
            .int("files", found.files as u64)
            .int("skipped", found.skipped as u64)
            .maybe_int("match_limit", keep.limit().map(|limit| limit as u64))
            .int("walk_limit", MAX_WALK_ENTRIES as u64)
            .maybe_label("reason", reason)
            .maybe_label("suggestion", reason.map(|_| NARROWING));
        text(
            &context,
            NAME,
            &found.header(),
            found.lines.join("\n"),
            truncation,
            meta,
        )
        .await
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
