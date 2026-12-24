//! Decides how each file request is served, by where its path lies.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::{
    FileAccess, FileErrorKind, FileForm, FilePlace, FileReply, FileRequest, ScanRequest,
    ScriptFiles,
    re_exports::{BoxFuture, CancellationToken, Links, WorkspacePath},
};
use frame_protocol::{
    self as frame, FileData, FileFailure, FileKind, FilePath, FileRequest as Asked, FileValue,
    OpenMode,
};
use futures_util::FutureExt;

use super::{Answer, convert, text};

mod change;

/// Stands in a listing for bytes of a name that are not UTF-8.
const REPLACEMENT: char = '\u{FFFD}';

/// How a request is served.
pub(super) enum Plan {
    Ask(Ask),
    /// By a `write` call on this project path.
    Write {
        path: String,
        data: FileData,
    },
}

/// Turns the port's answer on a path into the helper's.
type Finish = fn(Result<FileReply, FileFailure>, &str) -> Answer;

/// One request for the port.
pub(super) struct Ask {
    request: FileRequest,
    /// The path as texts name it.
    path: String,
    finish: Finish,
}

impl Ask {
    pub(super) fn answer(
        self,
        files: &dyn ScriptFiles,
        cancellation: CancellationToken,
    ) -> BoxFuture<'_, Answer> {
        async move {
            let reply = files.call(self.request, cancellation).await;
            let reply = reply.map_err(|error| {
                if error.kind() == FileErrorKind::NotFound && self.path.contains(REPLACEMENT) {
                    text::not_utf8_name(&self.path, files.folders().access)
                } else {
                    convert::failure(&error)
                }
            });
            (self.finish)(reply, &self.path)
        }
        .boxed()
    }
}

/// A located path and the way texts name it.
struct Named {
    place: FilePlace,
    text: String,
}

fn find(files: &dyn ScriptFiles, path: &FilePath) -> Result<Named, FileFailure> {
    let place = files
        .locate(path.as_str())
        .map_err(|error| convert::failure(&error))?;
    let text = match &place {
        FilePlace::Project(at) if !at.is_root() => shown(at),
        _ => path.as_str().to_owned(),
    };
    Ok(Named { place, text })
}

/// `path` with `/` between its parts.
fn shown(path: &WorkspacePath) -> String {
    let parts: Vec<_> = path
        .as_path()
        .iter()
        .map(|part| part.to_string_lossy())
        .collect();
    parts.join("/")
}

/// Decides on `request`; an error is an answer already.
pub(super) fn plan(files: &dyn ScriptFiles, request: Asked) -> Result<Plan, FileFailure> {
    let read = |path: &FilePath, request: fn(FilePlace) -> FileRequest| {
        let Named { place, text } = find(files, path)?;
        ask(request(place), text, whole)
    };
    match request {
        Asked::Read { path, form } => read(
            &path,
            match form {
                frame::FileForm::Text => |place| FileRequest::Read {
                    place,
                    form: FileForm::Text,
                },
                frame::FileForm::Bytes => |place| FileRequest::Read {
                    place,
                    form: FileForm::Bytes,
                },
            },
        ),
        Asked::Stat { path, links } => {
            let Named { place, text } = find(files, &path)?;
            let links = followed(links);
            ask(FileRequest::Stat { place, links }, text, whole)
        }
        Asked::List { path } => read(&path, |place| FileRequest::List { place }),
        Asked::Resolve { path } => read(&path, |place| FileRequest::Resolve { place }),
        Asked::Scan {
            path,
            max_depth,
            links,
        } => {
            let Named { place, text } = find(files, &path)?;
            let scan = ScanRequest {
                place,
                max_depth,
                links: followed(links),
            };
            ask(FileRequest::Scan(scan), text, whole)
        }
        Asked::Open {
            path,
            mode: OpenMode::Read,
        } => {
            let Named { place, text } = find(files, &path)?;
            ask(stat(place), text, opened)
        }
        _ if files.folders().access == FileAccess::ReadOnly => Err(text::read_only()),
        change => change::plan(files, change),
    }
}

fn ask(request: FileRequest, path: String, finish: Finish) -> Result<Plan, FileFailure> {
    Ok(Plan::Ask(Ask {
        request,
        path,
        finish,
    }))
}

const fn stat(place: FilePlace) -> FileRequest {
    FileRequest::Stat {
        place,
        links: Links::Follow,
    }
}

const fn followed(links: frame::Links) -> Links {
    match links {
        frame::Links::Follow => Links::Follow,
        frame::Links::Keep => Links::Keep,
    }
}

/// Passes the port's answer on.
fn whole(reply: Result<FileReply, FileFailure>, path: &str) -> Answer {
    convert::answer(reply?, path)
}

/// Answers `open` for reading, which only needs a file to be there.
fn opened(reply: Result<FileReply, FileFailure>, path: &str) -> Answer {
    match whole(reply, path)? {
        FileValue::Stat(stat) if stat.kind == FileKind::Folder => Err(text::is_folder(path)),
        _ => Ok(FileValue::Done),
    }
}
