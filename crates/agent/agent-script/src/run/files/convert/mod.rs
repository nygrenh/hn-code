//! The port's values in the form the helper gets them.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::{FileError, FileErrorKind, FileReply};
use frame_protocol::{
    FileData, FileFailure, FileFailureKind, FileKind, FilePath, FileStat, FileTree, FileValue,
    MAX_TEXT_BYTES, TreeEntry, TreeFolder,
};

use super::{Answer, text};

/// Bytes of an encoded name, entry or folder beside its text, generously.
const ITEM_BYTES: usize = 8;
/// Bytes of an answer beside its items.
const ANSWER_BYTES: usize = 1024;

/// Makes the helper's answer; `path` is the one the script asked for.
pub(super) fn answer(reply: FileReply, path: &str) -> Answer {
    Ok(match reply {
        FileReply::Text(text) => FileValue::Content(FileData::Text(text)),
        FileReply::Bytes(bytes) => FileValue::Content(FileData::Bytes(bytes)),
        FileReply::Stat(stat) => FileValue::Stat(FileStat {
            kind: kind(stat.kind),
            permissions: stat.permissions,
            size: stat.size,
            modified_ns: stat.modified_ns,
        }),
        FileReply::Names(names) => {
            fits(names.iter().map(String::as_str), path)?;
            FileValue::Names(names)
        }
        FileReply::Tree(tree) => FileValue::Tree(listed(tree, path)?),
        FileReply::Path(real) => FileValue::Path(
            FilePath::try_new(real).map_err(|_invalid| text::resolved_too_long(path))?,
        ),
        FileReply::Written(count) => FileValue::Written(count),
        FileReply::Done => FileValue::Done,
    })
}

pub(super) fn failure(error: &FileError) -> FileFailure {
    let kind = match error.kind() {
        FileErrorKind::NotFound => FileFailureKind::NotFound,
        FileErrorKind::Exists => FileFailureKind::Exists,
        FileErrorKind::IsDirectory => FileFailureKind::IsDirectory,
        FileErrorKind::NotDirectory => FileFailureKind::NotDirectory,
        FileErrorKind::Permission => FileFailureKind::Permission,
        FileErrorKind::CrossDevice => FileFailureKind::CrossDevice,
        FileErrorKind::TooLarge => FileFailureKind::TooLarge,
        FileErrorKind::NotUtf8 => FileFailureKind::NotUtf8,
        FileErrorKind::Other => FileFailureKind::Other,
    };
    text::failure(kind, error.text())
}

const fn kind(kind: agent::FileKind) -> FileKind {
    match kind {
        agent::FileKind::File => FileKind::File,
        agent::FileKind::Folder => FileKind::Folder,
        agent::FileKind::Symlink => FileKind::Symlink,
        agent::FileKind::Other => FileKind::Other,
    }
}

/// Refuses a listing that no transfer can carry.
fn fits<'a>(names: impl Iterator<Item = &'a str>, path: &str) -> Result<(), FileFailure> {
    let bytes = names.fold(ANSWER_BYTES, |bytes, name| bytes + name.len() + ITEM_BYTES);
    if bytes > MAX_TEXT_BYTES {
        return Err(text::listing_too_large(path));
    }
    Ok(())
}

fn listed(tree: agent::FileTree, path: &str) -> Result<FileTree, FileFailure> {
    let names = tree.folders.iter().flat_map(|folder| {
        let entries = folder.entries.iter().map(|entry| entry.name.as_str());
        std::iter::once(folder.path.as_str()).chain(entries)
    });
    fits(names, path)?;
    let folders = tree.folders.into_iter().map(|folder| TreeFolder {
        path: folder.path,
        entries: folder
            .entries
            .into_iter()
            .map(|entry| TreeEntry {
                name: entry.name,
                kind: kind(entry.kind),
                is_link: entry.is_link,
            })
            .collect(),
    });
    FileTree::try_new(folders).map_err(|error| {
        if error.kind() == frame_protocol::ErrorKind::TooLarge {
            text::listing_too_large(path)
        } else {
            tracing::warn!(%error, "the file port gave an invalid listing");
            text::failure(
                FileFailureKind::Other,
                format!("'{path}' cannot be listed."),
            )
        }
    })
}
