//! Bounded depth-first directory walk that never follows symlinks.
use crate::prelude::*;

use super::{EntryInfo, Listing, WalkLimits, WorkspacePath, local::io_error, path::GIT_DIR};
use std::{
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
};

/// Walks the directory `real`, reporting paths under `start`.
pub(super) fn walk(
    real: &Path,
    start: &WorkspacePath,
    limits: WalkLimits,
    hidden: Option<&Path>,
) -> Result<Listing, Error> {
    let mut listing = Listing::default();
    // Stack of directories to visit: (real path, workspace path, depth of their entries).
    let mut pending: Vec<(PathBuf, WorkspacePath, usize)> =
        vec![(real.to_path_buf(), start.clone(), 1)];
    while let Some((directory, relative, depth)) = pending.pop() {
        let mut names: Vec<OsString> = fs::read_dir(&directory)
            .map_err(io_error)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<Result<_, _>>()
            .map_err(io_error)?;
        names.retain(|name| name != OsStr::new(GIT_DIR));
        names.sort();
        let mut subdirectories = Vec::new();
        for name in names {
            if listing.entries.len() == limits.max_entries() {
                listing.truncated = true;
                return Ok(listing);
            }
            let entry_real = directory.join(&name);
            if hidden == Some(entry_real.as_path()) {
                continue;
            }
            let metadata = match fs::symlink_metadata(&entry_real) {
                Ok(metadata) => metadata,
                // Removed between listing and stat: skip it.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(io_error(error)),
            };
            let entry_path = relative.child(&name);
            if metadata.is_dir() && depth < limits.max_depth() {
                subdirectories.push((entry_real, entry_path.clone(), depth + 1));
            }
            listing
                .entries
                .push(EntryInfo::from_metadata(entry_path, &metadata));
        }
        // Reverse so the stack pops subdirectories in name order.
        pending.extend(subdirectories.into_iter().rev());
    }
    Ok(listing)
}
