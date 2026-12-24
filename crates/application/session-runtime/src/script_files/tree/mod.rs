//! Folder trees and entries in the form a script gets them.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    ffi::OsString,
    fs::Metadata,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use agent::{FileKind, FileStat, FileTree};
use folder::EntryKind;

const fn kind(kind: EntryKind) -> FileKind {
    match kind {
        EntryKind::File => FileKind::File,
        EntryKind::Directory => FileKind::Folder,
        EntryKind::Symlink => FileKind::Symlink,
        EntryKind::Other => FileKind::Other,
    }
}

/// The name as text; one that is not Unicode is shown with replacement characters.
fn text(name: OsString) -> String {
    name.into_string()
        .unwrap_or_else(|name| name.to_string_lossy().into_owned())
}

/// `path` with `/` between its parts.
pub(super) fn slashed(path: &Path) -> String {
    let parts: Vec<_> = path.iter().map(|part| part.to_string_lossy()).collect();
    parts.join("/")
}

pub(super) fn names(tree: folder::Tree) -> Vec<String> {
    let entries = tree.folders.into_iter().flat_map(|folder| folder.entries);
    entries.map(|entry| text(entry.name)).collect()
}

pub(super) fn whole(tree: folder::Tree) -> FileTree {
    let folders = tree.folders.into_iter().map(|folder| agent::TreeFolder {
        path: slashed(&folder.path),
        entries: folder
            .entries
            .into_iter()
            .map(|entry| agent::TreeEntry {
                name: text(entry.name),
                kind: kind(entry.kind),
                is_link: entry.is_link,
            })
            .collect(),
    });
    FileTree {
        folders: folders.collect(),
    }
}

pub(super) fn stat(metadata: &Metadata) -> FileStat {
    FileStat {
        kind: kind(EntryKind::from(metadata)),
        permissions: permissions(metadata),
        size: metadata.len(),
        modified_ns: metadata.modified().map_or(0, nanoseconds),
    }
}

/// Nanoseconds since the epoch, negative before it, at the bounds of the type if beyond.
fn nanoseconds(time: SystemTime) -> i64 {
    let count = |span: Duration| i64::try_from(span.as_nanos());
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => count(after).unwrap_or(i64::MAX),
        Err(before) => count(before.duration()).map_or(i64::MIN, |before| -before),
    }
}

#[cfg(unix)]
fn permissions(metadata: &Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o7777
}

/// What Python makes up on such a system.
#[cfg(not(unix))]
fn permissions(metadata: &Metadata) -> u32 {
    let write = if metadata.permissions().readonly() {
        0
    } else {
        0o222
    };
    let enter = if metadata.is_dir() { 0o111 } else { 0 };
    0o444 | write | enter
}
