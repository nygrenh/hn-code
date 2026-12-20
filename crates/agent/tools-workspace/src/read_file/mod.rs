//! `read_file{path, range?}`: a bounded, line-ranged read of one text file.
use crate::prelude::*;

use agent::{
    Effect, OutputKind, PolicySubject, Tool, ToolArgs, ToolContext, ToolDescriptor, ToolOutcome,
    Truncation,
};
use base::BoxFuture;
use folder::ReadWindow;
use serde::Deserialize;
use std::{fmt, time::Duration};

use crate::{
    args::{parse, slash_path, workspace_path},
    bounded::blocking,
    registry::{describe, path_subject},
    report::{finish, text, unfinished},
};

const NAME: &str = "read_file";
const DESCRIPTION: &str = "Read a UTF-8 text file in the workspace. `path` is relative to the \
    workspace root. `range` selects lines, numbered from 1 and inclusive; without it the whole \
    file is read. Long output is cut; read further with a later `range`.";
const SCHEMA: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"File path relative to the workspace root"},"range":{"type":"object","properties":{"start":{"type":"integer","minimum":1},"end":{"type":"integer","minimum":1}},"required":["start"],"additionalProperties":false}},"required":["path"],"additionalProperties":false}"#;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    path: String,
    #[serde(default)]
    range: Option<LineRange>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct LineRange {
    start: usize,
    #[serde(default)]
    end: Option<usize>,
}

/// Reads a text file; see the crate docs.
pub struct ReadFileTool {
    descriptor: ToolDescriptor,
}

impl ReadFileTool {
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
                (Duration::from_secs(30), Duration::from_secs(60)),
                OutputKind::Text,
            )?,
        })
    }

    async fn run(&self, context: ToolContext<'_>, args: ToolArgs) -> Result<ToolOutcome, Error> {
        let Args { path, range } = parse(&args)?;
        let path = workspace_path(&path)?;
        let shown = slash_path(&path);
        let step = blocking(&context, NAME, move |workspace| {
            let read = workspace
                .read(&path, ReadWindow::head(workspace.limits().max_read_bytes()))
                .map_err(crate::args::from_folder)?;
            let truncated = read.is_truncated();
            let (header, body) = select_lines(read.bytes(), range, truncated)?;
            Ok((header, body, truncated))
        })
        .await;
        let (header, body, cut) = match unfinished(step, NAME) {
            Ok(selected) => selected?,
            Err(stopped) => return Ok(stopped.into()),
        };
        let truncation = if cut {
            Truncation::Truncated
        } else {
            Truncation::Complete
        };
        text(
            &context,
            NAME,
            &format!("{shown}: {header}"),
            body,
            truncation,
        )
        .await
    }
}

impl Tool for ReadFileTool {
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

    fn policy_subject(&self, args: &ToolArgs) -> PolicySubject {
        parse::<Args>(args)
            .map_or_else(|_| PolicySubject::opaque(), |args| path_subject(&args.path))
    }
}

impl fmt::Debug for ReadFileTool {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReadFileTool")
            .field("descriptor", &self.descriptor)
            .finish()
    }
}

/// Picks `range` from the read bytes; returns the summary header and the text.
fn select_lines(
    bytes: &[u8],
    range: Option<LineRange>,
    truncated: bool,
) -> Result<(String, String), Error> {
    if bytes.contains(&0) {
        return Err(tools_workspace_err!(NotText, "file is binary, not text"));
    }
    // A read cut at the limit may split a character; only that tail is replaced.
    let contents = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = contents.split_inclusive('\n').collect();
    let total = lines.len();
    let (start, end) = match range {
        None => (1, total),
        Some(LineRange { start, end }) => {
            let end = end.unwrap_or(total).min(total);
            if start == 0 || (total > 0 && start > total) || end < start {
                let message = format!("range is outside the file's {total} lines");
                return Err(tools_workspace_err!(InvalidArguments, message));
            }
            (start, end)
        }
    };
    let body: String = lines
        .get(start.saturating_sub(1)..end)
        .unwrap_or_default()
        .concat();
    let mut header = if total == 0 {
        "empty file".to_owned()
    } else {
        format!("lines {start}-{end} of {total}")
    };
    if truncated {
        header.push_str(" (the file exceeds the read limit; later lines are not readable)");
    }
    Ok((header, body))
}
