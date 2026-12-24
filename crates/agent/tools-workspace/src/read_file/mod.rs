//! `read_file{path, range? | offset?, limit?}`: a bounded read of one text file.
use crate::prelude::*;

use agent::{
    BodyKind, Effect, OutputKind, PolicySubject, Prepared, Sighting, Tool, ToolArgs, ToolContext,
    ToolDescriptor, ToolOutcome, ToolPorts, re_exports::BlobDigest,
};
use base::BoxFuture;
use folder::{FileStamp, ReadWindow, WorkspaceHandle, WorkspacePath};
use serde::Deserialize;
use std::{fmt, time::Duration};

use crate::{
    args::{from_folder, parse, relative_path, slash_path, workspace_path},
    bounded::{Stop, blocking},
    registry::{describe, path_subject},
    report::{INVALID_UTF8, Meta, finish, refused, text, unfinished},
    seen::{known_as, note, part},
    shape::{Decl, OPT, REQ, Ty, signature},
};

mod lines;
mod window;

const NAME: &str = "read_file";
const DESCRIPTION: &str = "Read a UTF-8 text file in the workspace. `path` is relative to the \
    workspace root. By default the file is read from its start. `range` selects lines, numbered \
    from 1 and inclusive. Alternatively `offset` and `limit` select a byte window; do not \
    combine them with `range`. Output is bounded: when the result says it is truncated, the \
    rest was not returned, so continue with `offset` set to the reported next offset. Scripts \
    must check `truncated` before treating text as the whole file. Invalid UTF-8 is replaced, \
    with `reason` invalid_utf8; a file with NUL bytes is refused.";
const SCHEMA: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"File path relative to the workspace root"},"range":{"type":"object","properties":{"start":{"type":"integer","minimum":1},"end":{"type":"integer","minimum":1}},"required":["start"],"additionalProperties":false},"offset":{"type":"integer","minimum":0,"description":"Byte offset to start at; excludes range"},"limit":{"type":"integer","minimum":1,"description":"Most bytes to return; excludes range"}},"required":["path"],"additionalProperties":false}"#;

const INPUT: &[Decl] = &[
    (
        "path",
        Ty::Text,
        REQ,
        "File path relative to the workspace root.",
    ),
    (
        "offset",
        Ty::Int,
        OPT,
        "Byte offset to start at; excludes range.",
    ),
    (
        "limit",
        Ty::Int,
        OPT,
        "Most bytes to return; excludes range.",
    ),
];
const OUTPUT: &[Decl] = &[
    ("path", Ty::Text, REQ, ""),
    (
        "first_line",
        Ty::Int,
        OPT,
        "number of the first returned line; None after a byte offset",
    ),
    (
        "total_lines",
        Ty::Int,
        OPT,
        "lines in the file; None when its end was not reached",
    ),
    ("size", Ty::Int, REQ, "bytes in the file"),
    (
        "next_offset",
        Ty::Int,
        OPT,
        "pass as offset to read on; None at the end of the file",
    ),
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    path: String,
    #[serde(default)]
    range: Option<LineRange>,
    #[serde(default)]
    offset: Option<u64>,
    #[serde(default)]
    limit: Option<u64>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct LineRange {
    start: usize,
    #[serde(default)]
    end: Option<usize>,
}

/// What a read produced, before it becomes an outcome.
struct Read {
    header: String,
    text: String,
    truncated: bool,
    lossy: bool,
    meta: Meta,
    /// The file without links in its path, and what the script then knows of it.
    seen: (WorkspacePath, Sighting),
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
        let descriptor = describe(
            NAME,
            DESCRIPTION,
            SCHEMA,
            Effect::ReadWorkspace.into(),
            (Duration::from_secs(30), Duration::from_secs(60)),
            OutputKind::Text,
        )?;
        Ok(Self {
            descriptor: descriptor.with_signature(signature(INPUT, OUTPUT, BodyKind::Text)?),
        })
    }

    async fn run(&self, context: ToolContext<'_>, args: ToolArgs) -> Result<ToolOutcome, Error> {
        let Args {
            path,
            range,
            offset,
            limit,
        } = parse(&args)?;
        if range.is_some() && (offset.is_some() || limit.is_some()) {
            return Err(tools_workspace_err!(
                InvalidArguments,
                "range cannot be combined with offset or limit"
            ));
        }
        if let Some(LineRange { start, end }) = range
            && (start == 0 || end.is_some_and(|end| end < start))
        {
            return Err(tools_workspace_err!(
                InvalidArguments,
                "range must start at line 1 or later and not end before it starts"
            ));
        }
        if limit == Some(0) {
            return Err(tools_workspace_err!(
                InvalidArguments,
                "limit must be at least 1"
            ));
        }
        let path = workspace_path(&path)?;
        let shown = slash_path(&path);
        let stop = Stop::of(&context);
        let file = path.clone();
        let step = blocking(&context, NAME, move |workspace| match range {
            Some(range) => read_lines(workspace, &file, range, &stop),
            None => read_bytes(workspace, &file, offset.unwrap_or(0), limit),
        })
        .await;
        let read = match unfinished(step, NAME) {
            Ok(done) => done?,
            Err(stopped) => return Ok(stopped.into()),
        };
        let Some(read) = read else {
            return Ok(stopped(&context).into());
        };
        let (real, sighting) = &read.seen;
        note(&context, real, *sighting);
        let meta = read
            .meta
            .text("path", &shown)
            .truncated(read.truncated.then_some("read_limit"))
            .noted(read.lossy.then_some(INVALID_UTF8));
        text(
            &context,
            NAME,
            &format!("{shown}: {}", read.header),
            read.text,
            meta,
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

impl fmt::Debug for ReadFileTool {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReadFileTool")
            .field("descriptor", &self.descriptor)
            .finish()
    }
}

/// How a scan that fired its stop ends: cancelled, else timed out.
fn stopped(context: &ToolContext<'_>) -> crate::report::Stopped {
    if context.cancellation().is_cancelled() {
        crate::report::Stopped::Cancelled(NAME)
    } else {
        crate::report::Stopped::TimedOut(NAME)
    }
}

/// What a read of `bytes` from the version with `stamp` shows of the file.
fn seen(
    workspace: &dyn WorkspaceHandle,
    path: &WorkspacePath,
    (stamp, bytes): (&FileStamp, &[u8]),
    complete: bool,
) -> (WorkspacePath, Sighting) {
    let sighting = if complete {
        Sighting::Whole(BlobDigest::of(bytes))
    } else {
        part(workspace, path, stamp)
    };
    (known_as(workspace, path), sighting)
}

fn read_lines(
    workspace: &dyn WorkspaceHandle,
    path: &WorkspacePath,
    range: LineRange,
    stop: &Stop,
) -> Result<Option<Read>, Error> {
    let budget = workspace.limits().max_read_bytes();
    let Some(selected) = lines::select(workspace, path, (range.start, range.end), budget, stop)?
    else {
        return Ok(None);
    };
    let seen = seen(
        workspace,
        path,
        (&selected.stamp, &selected.bytes),
        selected.bytes.len() as u64 == selected.file_size,
    );
    let decoded = String::from_utf8_lossy(&selected.bytes);
    let lossy = matches!(decoded, std::borrow::Cow::Owned(_));
    let of = selected
        .total_lines
        .map_or_else(String::new, |total| format!(" of {total}"));
    let mut header = format!("lines {}-{}{of}", selected.first_line, selected.last_line);
    if selected.cut
        && let Some(next) = selected.next_offset
    {
        header.push_str(&format!(
            "; truncated at the read limit, continue with offset {next}"
        ));
    }
    let meta = Meta::default()
        .int("first_line", selected.first_line as u64)
        .maybe_int(
            "total_lines",
            selected.total_lines.map(|total| total as u64),
        )
        .int("size", selected.file_size)
        .maybe_int("next_offset", selected.next_offset);
    Ok(Some(Read {
        header,
        text: decoded.into_owned(),
        truncated: selected.cut,
        lossy,
        meta,
        seen,
    }))
}

fn read_bytes(
    workspace: &dyn WorkspaceHandle,
    path: &WorkspacePath,
    offset: u64,
    limit: Option<u64>,
) -> Result<Option<Read>, Error> {
    let bound = workspace.limits().max_read_bytes();
    let window_bytes = limit.map_or(bound, |limit| limit.min(bound));
    let read = workspace
        .read(path, ReadWindow::new(offset, window_bytes))
        .map_err(from_folder)?;
    let size = read.file_size();
    if offset > size {
        let message = format!("offset {offset} is past the end of the file ({size} bytes)");
        return Err(tools_workspace_err!(InvalidArguments, message));
    }
    window::reject_nul(read.bytes(), offset)?;
    let end = offset.saturating_add(read.bytes().len() as u64);
    let tail = window::incomplete_tail(read.bytes());
    let ahead = if tail > 0 && end < size {
        workspace
            .read(path, ReadWindow::new(end, window::MAX_AHEAD))
            .map_err(from_folder)?
            .into_bytes()
    } else {
        Vec::new()
    };
    let decoded = window::decode(read.bytes(), &ahead, window_bytes)?;
    let consumed = decoded.consumed as u64;
    let next = offset + consumed;
    let next_offset = (next < size).then_some(next);
    let seen = seen(
        workspace,
        path,
        (read.stamp(), read.bytes()),
        offset == 0 && next_offset.is_none(),
    );
    let wanted = limit.unwrap_or(u64::MAX).min(size - offset);
    let truncated = consumed < wanted;
    let mut header = if size == 0 {
        "empty file".to_owned()
    } else {
        format!("bytes {offset}-{next} of {size}")
    };
    if truncated && let Some(next) = next_offset {
        header.push_str(&format!("; truncated, continue with offset {next}"));
    }
    let meta = Meta::default()
        .maybe_int("first_line", (offset == 0).then_some(1))
        .maybe_int(
            "total_lines",
            (offset == 0 && next_offset.is_none()).then(|| decoded.text.lines().count() as u64),
        )
        .int("size", size)
        .maybe_int("next_offset", next_offset);
    Ok(Some(Read {
        header,
        text: decoded.text,
        truncated,
        lossy: decoded.lossy,
        meta,
        seen,
    }))
}
