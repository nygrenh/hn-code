//! Bounded depth-first directory walk that never follows symlinks.
use crate::prelude::*;

use super::{
    EntryInfo, IgnoredFiles, Listing, WalkLimits, WorkspacePath, local::io_error, path::GIT_DIR,
};
use rules::{RuleReader, Rules};
use std::{
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
};

mod rules;

/// Pattern checks one walk makes at most: entries times the patterns in force.
const MAX_PATTERN_CHECKS: usize = 100_000_000;

/// A directory still to be listed.
struct Pending {
    real: PathBuf,
    path: WorkspacePath,
    /// Depth of its entries.
    depth: usize,
    /// The rules of the directories above it.
    rules: Rules,
}

/// The names of one directory, sorted.
struct Names {
    /// Each name and whether it is a directory itself, not a link to one.
    names: Vec<(OsString, bool)>,
    /// Whether more names exist than were read.
    cut: bool,
}

/// Walks the directory `real` inside `root`, reporting paths under `start`.
pub(super) fn walk(
    root: &Path,
    real: &Path,
    start: &WorkspacePath,
    limits: WalkLimits,
    hidden: Option<&Path>,
) -> Result<Listing, Error> {
    let mut listing = Listing::default();
    let mut unexamined = limits.max_examined();
    let mut checks = MAX_PATTERN_CHECKS;
    let mut reader = match limits.ignored() {
        IgnoredFiles::Skip => Some(RuleReader::new(root)),
        IgnoredFiles::Include => None,
    };
    let mut pending = vec![Pending {
        real: real.to_path_buf(),
        path: start.clone(),
        depth: 1,
        rules: reader
            .as_mut()
            .map_or_else(Rules::default, |reader| reader.above(real)),
    }];
    while let Some(directory) = pending.pop() {
        let rules = match &mut reader {
            Some(reader) => reader.enter(&directory.rules, &directory.real),
            None => Rules::default(),
        };
        let Names { names, cut } = read_names(&directory.real, unexamined)?;
        unexamined -= names.len();
        let mut subdirectories = Vec::new();
        for (name, is_directory) in names {
            let Some(left) = checks.checked_sub(rules.patterns()) else {
                listing.truncated = true;
                return Ok(listing);
            };
            checks = left;
            let real = directory.real.join(&name);
            if name == OsStr::new(GIT_DIR)
                || hidden == Some(real.as_path())
                || rules.ignore(&real, is_directory)
            {
                continue;
            }
            if listing.entries.len() == limits.max_entries() {
                listing.truncated = true;
                return Ok(listing);
            }
            let metadata = match fs::symlink_metadata(&real) {
                Ok(metadata) => metadata,
                // Removed between listing and stat: skip it.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(io_error(error)),
            };
            let path = directory.path.child(&name);
            if metadata.is_dir() && directory.depth < limits.max_depth() {
                subdirectories.push(Pending {
                    real,
                    path: path.clone(),
                    depth: directory.depth + 1,
                    rules: rules.clone(),
                });
            }
            listing
                .entries
                .push(EntryInfo::from_metadata(path, &metadata));
        }
        if cut {
            listing.truncated = true;
            return Ok(listing);
        }
        // Reverse so the stack pops subdirectories in name order.
        pending.extend(subdirectories.into_iter().rev());
    }
    Ok(listing)
}

/// Reads at most `max` names, so a huge directory cannot exhaust memory.
fn read_names(directory: &Path, max: usize) -> Result<Names, Error> {
    let mut names = Vec::new();
    let mut cut = false;
    for entry in fs::read_dir(directory).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        if names.len() == max {
            cut = true;
            break;
        }
        let is_directory = entry.file_type().is_ok_and(|kind| kind.is_dir());
        names.push((entry.file_name(), is_directory));
    }
    names.sort();
    Ok(Names { names, cut })
}
