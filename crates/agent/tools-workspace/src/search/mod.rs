//! `search{pattern, path_glob?, literal?}`: a bounded in-process walk and line match.
use crate::prelude::*;

use agent::{
    Effect, OutputKind, Tool, ToolArgs, ToolContext, ToolDescriptor, ToolOutcome, Truncation,
};
use base::BoxFuture;
use folder::{EntryKind, ReadWindow, WalkLimits, WorkspaceHandle, WorkspacePath};
use regex::{Regex, RegexBuilder};
use runtime_base::CancellationToken;
use serde::Deserialize;
use std::{
    fmt,
    time::{Duration, Instant},
};

use crate::{
    args::{from_folder, parse, slash_path},
    bounded::blocking,
    glob,
    registry::describe,
    report::{finish, text, unfinished},
};

const NAME: &str = "search";
const DESCRIPTION: &str = "Search the workspace's text files line by line. `pattern` is a \
    regular expression, or plain text when `literal` is true. `path_glob` limits the files: \
    `*` and `?` match within a path segment, `**` spans segments, and a glob without `/` \
    matches file names. Results are bounded.";
const SCHEMA: &str = r#"{"type":"object","properties":{"pattern":{"type":"string","description":"Regular expression, or text when literal is true"},"path_glob":{"type":"string","description":"Glob over paths relative to the workspace root"},"literal":{"type":"boolean","default":false}},"required":["pattern"],"additionalProperties":false}"#;

/// Longest accepted pattern or glob, in bytes.
const MAX_PATTERN_BYTES: usize = 1024;
/// Compiled regex size bound.
const MAX_REGEX_BYTES: usize = 1024 * 1024;
/// Entries the walk visits at most.
const MAX_WALK_ENTRIES: usize = 20_000;
/// Directory depth the walk descends to.
const MAX_WALK_DEPTH: usize = 64;
/// Larger files are skipped.
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// Matches reported at most.
pub(crate) const MAX_MATCHES: usize = 200;
/// Matched lines are cut to this many bytes.
const MAX_LINE_BYTES: usize = 240;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    pattern: String,
    #[serde(default)]
    path_glob: Option<String>,
    #[serde(default)]
    literal: bool,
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
        Ok(Self {
            descriptor: describe(
                NAME,
                DESCRIPTION,
                SCHEMA,
                Effect::ReadWorkspace.into(),
                (Duration::from_secs(30), Duration::from_secs(120)),
                OutputKind::Text,
            )?,
        })
    }

    async fn run(&self, context: ToolContext<'_>, args: ToolArgs) -> Result<ToolOutcome, Error> {
        let Args {
            pattern,
            path_glob,
            literal,
        } = parse(&args)?;
        let matcher = compile(&pattern, literal)?;
        if path_glob
            .as_ref()
            .is_some_and(|glob| glob.len() > MAX_PATTERN_BYTES)
        {
            return Err(tools_workspace_err!(
                InvalidArguments,
                "path_glob is too long"
            ));
        }
        let stop = Stop {
            cancellation: context.cancellation().clone(),
            deadline: context.deadline(),
        };
        let step = blocking(&context, NAME, move |workspace| {
            scan(workspace, &matcher, path_glob.as_deref(), &stop)
        })
        .await;
        let found = match unfinished(step, NAME) {
            Ok(found) => found?,
            Err(stopped) => return Ok(stopped.into()),
        };
        let truncation = if found.match_bound || found.walk_bound || found.stopped {
            Truncation::Truncated
        } else {
            Truncation::Complete
        };
        text(
            &context,
            NAME,
            &found.header(),
            found.lines.join("\n"),
            truncation,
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

/// Lets the blocking scan end early on Stop or the deadline.
struct Stop {
    cancellation: CancellationToken,
    deadline: Instant,
}

impl Stop {
    fn reached(&self) -> bool {
        self.cancellation.is_cancelled() || Instant::now() >= self.deadline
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
    fn header(&self) -> String {
        let mut header = format!("{} matches in {} files", self.lines.len(), self.files);
        if self.match_bound {
            header.push_str(&format!("; stopped at {MAX_MATCHES} matches"));
        }
        if self.walk_bound {
            header.push_str("; the walk hit its entry bound, narrow path_glob");
        }
        if self.stopped {
            header.push_str("; stopped early by the deadline or a stop");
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
    matcher: &Regex,
    path_glob: Option<&str>,
    stop: &Stop,
) -> Result<Found, Error> {
    let limits = WalkLimits::new(MAX_WALK_ENTRIES, MAX_WALK_DEPTH);
    let listing = workspace
        .walk(&WorkspacePath::root(), limits)
        .map_err(from_folder)?;
    let max_bytes = MAX_FILE_BYTES.min(workspace.limits().max_read_bytes());
    let mut found = Found {
        walk_bound: listing.is_truncated(),
        ..Found::default()
    };
    for entry in listing.entries() {
        if entry.kind() != EntryKind::File {
            continue;
        }
        let path = slash_path(entry.path());
        if path_glob.is_some_and(|glob| !glob::matches(glob, &path)) {
            continue;
        }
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
    Ok(found)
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
