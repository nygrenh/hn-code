//! The bounded project walk that `search` and `find_files` share.
use crate::prelude::*;

use folder::{
    EntryInfo, EntryKind, IgnoredFiles, Listing, WalkLimits, WorkspaceHandle, WorkspacePath,
};

use crate::{
    args::{from_folder, slash_path},
    glob,
};

/// Entries one walk returns at most; ignored ones that are left out do not count.
pub(crate) const MAX_WALK_ENTRIES: usize = 20_000;
/// Says in a header that the walk was cut.
pub(crate) const WALK_CUT: &str = "truncated: the project walk stopped at its limit";
/// Directory depth the walk descends to.
const MAX_WALK_DEPTH: usize = 64;

/// Walks the tree under `start`. Blocking.
pub(crate) fn walk(
    workspace: &dyn WorkspaceHandle,
    start: &WorkspacePath,
    include_ignored: bool,
) -> Result<Listing, Error> {
    let ignored = if include_ignored {
        IgnoredFiles::Include
    } else {
        IgnoredFiles::Skip
    };
    let limits = WalkLimits::new(MAX_WALK_ENTRIES, MAX_WALK_DEPTH, ignored);
    workspace.walk(start, limits).map_err(from_folder)
}

/// Whether `path` names something other than a folder, through links that stay in the project.
///
/// Fails for a path that is missing, leaves the project or is neither a file nor a folder.
pub(crate) fn is_file(
    workspace: &dyn WorkspaceHandle,
    path: &WorkspacePath,
) -> Result<bool, Error> {
    match workspace.check_directory(path) {
        Ok(()) => Ok(false),
        Err(error) if matches!(error.kind(), folder::ErrorKind::InvalidRequest { .. }) => {
            // Opening a pipe would block, so only what may be a file is read.
            let entry = workspace.stat(path).map_err(from_folder)?;
            if entry.is_some_and(|entry| entry.kind() == EntryKind::Other) {
                return Err(tools_workspace_err!(
                    InvalidArguments,
                    "workspace path is not a file or folder"
                ));
            }
            Ok(true)
        }
        Err(error) => Err(from_folder(error)),
    }
}

/// The regular files of `listing` whose path from the root matches `pattern`, in walk order.
pub(crate) fn files<'a>(
    listing: &'a Listing,
    pattern: Option<&'a str>,
) -> impl Iterator<Item = (&'a EntryInfo, String)> {
    listing
        .entries()
        .iter()
        .filter(|entry| entry.kind() == EntryKind::File)
        .map(|entry| (entry, slash_path(entry.path())))
        .filter(move |(_, path)| pattern.is_none_or(|glob| glob::matches(glob, path)))
}
