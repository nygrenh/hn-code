//! `search{pattern, path_glob?, literal?, include_ignored?}`: a bounded in-process walk and line match.
use crate::prelude::*;

use agent::{
    BodyKind, Effect, FieldType, OutputKind, Tool, ToolArgs, ToolContext, ToolDescriptor,
    ToolOutcome, Truncation,
};
use base::BoxFuture;
use folder::{Listing, ReadWindow, WorkspaceHandle, WorkspacePath};
use regex::{Regex, RegexBuilder};
use serde::Deserialize;
use std::{fmt, time::Duration};

use crate::{
    args::parse,
    bounded::{Stop, blocking},
    glob,
    registry::describe,
    report::{Meta, finish, text, unfinished},
    shape::{Decl, OPT, REQ, signature},
    walk::{MAX_WALK_ENTRIES, WALK_CUT, files, walk},
};

const NAME: &str = "search";
const DESCRIPTION: &str = "Search the workspace's text files line by line. `pattern` is a \
    regular expression, or plain text when `literal` is true. `path_glob` limits the files: \
    `*` and `?` match within a path segment, `**` spans segments, and a glob without `/` \
    matches file names. Files that git ignores are left out unless `include_ignored` is true. \
    Results are bounded by a match limit and a file-walk limit; when the \
    result is truncated, matches were left out, so narrow `path_glob` or `pattern`. Scripts must \
    check `truncated`. Files over 1 MiB and binary files are skipped and counted in `skipped`.";
const SCHEMA: &str = r#"{"type":"object","properties":{"pattern":{"type":"string","description":"Regular expression, or text when literal is true"},"path_glob":{"type":"string","description":"Glob over paths relative to the workspace root"},"literal":{"type":"boolean","default":false},"include_ignored":{"type":"boolean","default":false,"description":"Also search files that git ignores, such as build output"}},"required":["pattern"],"additionalProperties":false}"#;

/// Longest accepted pattern, in bytes.
const MAX_PATTERN_BYTES: usize = 1024;
/// Compiled regex size bound.
const MAX_REGEX_BYTES: usize = 1024 * 1024;
/// Larger files are skipped.
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// Matches reported at most.
pub(crate) const MAX_MATCHES: usize = 200;
/// Matched lines are cut to this many bytes.
const MAX_LINE_BYTES: usize = 240;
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
];
const OUTPUT: &[Decl] = &[
    ("matches", FieldType::Int, REQ, "Matches returned."),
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
        REQ,
        "Most matches one search returns.",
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
        } = parse(&args)?;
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
            .int("matches", found.lines.len() as u64)
            .int("files", found.files as u64)
            .int("skipped", found.skipped as u64)
            .int("match_limit", MAX_MATCHES as u64)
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

#[derive(Default)]
struct Found {
    lines: Vec<String>,
    files: usize,
    skipped: usize,
    match_bound: bool,
    walk_bound: bool,
    stopped: bool,
}

impl Found {
    /// The first limit that left matches out, if any.
    const fn reason(&self) -> Option<&'static str> {
        if self.match_bound {
            Some("match_limit")
        } else if self.walk_bound {
            Some("walk_limit")
        } else if self.stopped {
            Some("stopped")
        } else {
            None
        }
    }

    fn header(&self) -> String {
        let mut header = format!("{} matches in {} files", self.lines.len(), self.files);
        if self.match_bound {
            header.push_str(&format!(
                "; truncated at the {MAX_MATCHES}-match limit, more matches exist"
            ));
        }
        if self.walk_bound {
            header.push_str(&format!("; {WALK_CUT}, later files were not searched"));
        }
        if self.stopped {
            header.push_str("; truncated: stopped early by the deadline or a stop");
        }
        if self.reason().is_some() {
            header.push_str(&format!("; to continue, {NARROWING}"));
        }
        if self.skipped > 0 {
            header.push_str(&format!("; skipped {} large or binary files", self.skipped));
        }
        header
    }
}

fn compile(pattern: &str, literal: bool) -> Result<Regex, Error> {
    if pattern.is_empty() || pattern.len() > MAX_PATTERN_BYTES {
        return Err(tools_workspace_err!(
            InvalidArguments,
            "pattern must be 1 to 1024 bytes"
        ));
    }
    let source = if literal {
        regex::escape(pattern)
    } else {
        pattern.to_owned()
    };
    RegexBuilder::new(&source)
        .size_limit(MAX_REGEX_BYTES)
        .build()
        .map_err(|error| {
            let message = format!("invalid pattern: {error}");
            tools_workspace_err!(InvalidArguments, message, error)
        })
}

fn scan(
    workspace: &dyn WorkspaceHandle,
    listing: &Listing,
    matcher: &Regex,
    path_glob: Option<&str>,
    stop: &Stop,
) -> Found {
    let max_bytes = MAX_FILE_BYTES.min(workspace.limits().max_read_bytes());
    let mut found = Found {
        walk_bound: listing.is_truncated(),
        ..Found::default()
    };
    for (entry, path) in files(listing, path_glob) {
        if stop.reached() {
            found.stopped = true;
            break;
        }
        if entry.size() > max_bytes {
            found.skipped += 1;
            continue;
        }
        let read = match workspace.read(entry.path(), ReadWindow::head(max_bytes)) {
            Ok(read) => read,
            // Changed or removed since the walk; skip it.
            Err(_) => {
                found.skipped += 1;
                continue;
            }
        };
        if read.bytes().contains(&0) || read.is_truncated() {
            found.skipped += 1;
            continue;
        }
        let contents = String::from_utf8_lossy(read.bytes());
        let before = found.lines.len();
        for (index, line) in contents.lines().enumerate() {
            if !matcher.is_match(line) {
                continue;
            }
            if found.lines.len() == MAX_MATCHES {
                found.match_bound = true;
                break;
            }
            found
                .lines
                .push(format!("{path}:{}: {}", index + 1, cut(line)));
        }
        if found.lines.len() > before {
            found.files += 1;
        }
        if found.match_bound {
            break;
        }
    }
    found
}

fn cut(line: &str) -> &str {
    if line.len() <= MAX_LINE_BYTES {
        return line;
    }
    let mut end = MAX_LINE_BYTES;
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    line.get(..end).unwrap_or(line)
}
