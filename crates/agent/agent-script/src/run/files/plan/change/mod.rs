//! Changes: made at once in scratch, by a `write` call or not at all in the project.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::{
    FileAccess, FilePlace, FileReply, FileRequest, ScratchChange, ScriptFiles,
    re_exports::ScratchPath,
};
use frame_protocol::{
    FileData, FileFailure, FileKind, FilePath, FileRequest as Asked, FileValue, OpenMode,
};

use super::{Finish, Named, Plan, REPLACEMENT, ask, convert, find, stat, text, whole};
use crate::run::files::Answer;

/// Decides on a `request` that changes something.
pub(super) fn plan(files: &dyn ScriptFiles, request: Asked) -> Result<Plan, FileFailure> {
    match request {
        Asked::Write { path, data } => {
            let Named { place, text } = create(files, &path)?;
            match place {
                FilePlace::Project(_) => {
                    project_writable(files)?;
                    Ok(Plan::Write { path: text, data })
                }
                FilePlace::Scratch(path) => {
                    let data = content(data);
                    scratch(ScratchChange::Write { path, data }, text, whole)
                }
            }
        }
        Asked::Append { path, data } => {
            let Named { place, text } = create(files, &path)?;
            let path = only_scratch(files, place, || text::append(&text))?;
            let data = content(data);
            scratch(ScratchChange::Append { path, data }, text, whole)
        }
        Asked::WriteAt { path, offset, data } => {
            let Named { place, text } = find(files, &path)?;
            let path = only_scratch(files, place, || text::open_for_writing(&text))?;
            let data = content(data);
            scratch(ScratchChange::WriteAt { path, offset, data }, text, whole)
        }
        Asked::Open { path, mode } => {
            let Named { place, text } = create(files, &path)?;
            let data = agent::FileData::Text(String::new());
            let change = if mode == OpenMode::Append {
                let path = only_scratch(files, place, || text::append(&text))?;
                ScratchChange::Append { path, data }
            } else {
                let path = only_scratch(files, place, || text::open_for_writing(&text))?;
                ScratchChange::Write { path, data }
            };
            scratch(change, text, done)
        }
        Asked::Mkdir {
            path,
            parents,
            exist_ok,
        } => {
            let Named { place, text } = create(files, &path)?;
            // Code that makes sure of a folder may go on when it is there; nothing changes.
            if exist_ok && matches!(place, FilePlace::Project(_)) {
                let finish = match project_writable(files) {
                    Ok(()) => folder_exists,
                    Err(_refusal) => folder_exists_already,
                };
                return ask(stat(place), text, finish);
            }
            let path = only_scratch(files, place, || text::make_folder(&text))?;
            let change = ScratchChange::MakeFolder {
                path,
                parents,
                exist_ok,
            };
            scratch(change, text, whole)
        }
        Asked::Unlink { path } => {
            let Named { place, text } = find(files, &path)?;
            let path = only_scratch(files, place, text::remove)?;
            scratch(ScratchChange::RemoveFile { path }, text, whole)
        }
        Asked::Rmdir { path } => {
            let Named { place, text } = find(files, &path)?;
            let path = only_scratch(files, place, text::remove)?;
            scratch(ScratchChange::RemoveFolder { path }, text, whole)
        }
        Asked::Rename { from, to } => {
            let (from, to) = (find(files, &from)?, create(files, &to)?);
            match (from.place, to.place) {
                (FilePlace::Scratch(at), FilePlace::Scratch(to)) => {
                    let change = ScratchChange::Rename { from: at, to };
                    scratch(change, from.text, whole)
                }
                (FilePlace::Project(_), FilePlace::Project(_)) => {
                    project_writable(files).and(Err(text::remove()))
                }
                _ => project_writable(files).and(Err(text::move_between())),
            }
        }
        Asked::Read { .. }
        | Asked::Stat { .. }
        | Asked::List { .. }
        | Asked::Scan { .. }
        | Asked::Resolve { .. } => super::plan(files, request),
    }
}

/// Finds a path that may get a new entry, which must not take a name that a listing made up.
fn create(files: &dyn ScriptFiles, path: &FilePath) -> Result<Named, FileFailure> {
    let named = find(files, path)?;
    if named.text.contains(REPLACEMENT) {
        return Err(text::not_utf8_name(&named.text, files.folders().access));
    }
    Ok(named)
}

/// Refuses to change the project where only scratch may change.
fn project_writable(files: &dyn ScriptFiles) -> Result<(), FileFailure> {
    match files.folders().access {
        FileAccess::ReadWrite => Ok(()),
        FileAccess::ScratchOnly => Err(text::only_scratch()),
        FileAccess::ReadOnly => Err(text::read_only()),
    }
}

fn only_scratch(
    files: &dyn ScriptFiles,
    place: FilePlace,
    refusal: impl FnOnce() -> FileFailure,
) -> Result<ScratchPath, FileFailure> {
    match place {
        FilePlace::Scratch(path) => Ok(path),
        FilePlace::Project(_) => project_writable(files).and(Err(refusal())),
    }
}

fn scratch(change: ScratchChange, path: String, finish: Finish) -> Result<Plan, FileFailure> {
    ask(FileRequest::Change(change), path, finish)
}

fn content(data: FileData) -> agent::FileData {
    match data {
        FileData::Text(text) => agent::FileData::Text(text),
        FileData::Bytes(bytes) => agent::FileData::Bytes(bytes),
    }
}

/// Answers a change whose count nobody asked for.
fn done(reply: Result<FileReply, FileFailure>, _path: &str) -> Answer {
    reply.map(|_count| FileValue::Done)
}

fn folder_exists(reply: Result<FileReply, FileFailure>, path: &str) -> Answer {
    is_folder(reply, path).ok_or_else(|| text::make_folder(path))
}

/// As [`folder_exists`] where only scratch may change.
fn folder_exists_already(reply: Result<FileReply, FileFailure>, path: &str) -> Answer {
    is_folder(reply, path).ok_or_else(text::only_scratch)
}

fn is_folder(reply: Result<FileReply, FileFailure>, path: &str) -> Option<FileValue> {
    match whole(reply, path) {
        Ok(FileValue::Stat(stat)) if stat.kind == FileKind::Folder => Some(FileValue::Done),
        _ => None,
    }
}
