//! Walks from the root one name at a time, so no later link can lead out.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io,
    os::{fd::OwnedFd, unix::ffi::OsStrExt},
    path::Path,
    time::{Duration, SystemTime},
};

use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, Stat, open, openat, statat};

use super::{Description, EntryKind};

const FOLDER: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
// A pipe put in place of the file must not wait for a writer.
const FILE: OFlags = OFlags::RDONLY
    .union(OFlags::NONBLOCK)
    .union(OFlags::NOCTTY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// Opens `path`, relative to the folder `root`, for reading.
pub(in crate::files) fn open_file(root: &Path, path: &Path) -> io::Result<File> {
    let (parent, name) = parent_of(root, path)?;
    Ok(openat(&parent, name, FILE, Mode::empty())?.into())
}

/// Describes the entry `path` itself, relative to the folder `root`.
pub(in crate::files) fn describe(root: &Path, path: &Path) -> io::Result<Description> {
    let (parent, name) = parent_of(root, path)?;
    describe_in(&parent, name)
}

fn parent_of<'a>(root: &Path, path: &'a Path) -> io::Result<(OwnedFd, &'a OsStr)> {
    let name = path.file_name().unwrap_or(OsStr::new("."));
    let parent = path.parent().unwrap_or(Path::new(""));
    Ok((walk(root, parent)?, name))
}

fn walk(root: &Path, path: &Path) -> io::Result<OwnedFd> {
    let mut folder = open(root, FOLDER, Mode::empty())?;
    for name in path {
        folder = openat(&folder, name, FOLDER, Mode::empty())?;
    }
    Ok(folder)
}

fn describe_in(folder: &OwnedFd, name: &OsStr) -> io::Result<Description> {
    let stat = statat(folder, name, AtFlags::SYMLINK_NOFOLLOW)?;
    Ok(Description {
        kind: match FileType::from_raw_mode(stat.st_mode) {
            FileType::RegularFile => EntryKind::File,
            FileType::Directory => EntryKind::Directory,
            FileType::Symlink => EntryKind::Symlink,
            _ => EntryKind::Other,
        },
        size: u64::try_from(stat.st_size).unwrap_or(0),
        modified: modified(&stat),
    })
}

fn modified(stat: &Stat) -> Option<SystemTime> {
    let seconds = i128::from(stat.st_mtime);
    let nanos = Duration::from_nanos(u64::try_from(i128::from(stat.st_mtime_nsec)).ok()?);
    let distance = Duration::from_secs(u64::try_from(seconds.unsigned_abs()).ok()?);
    let whole = if seconds < 0 {
        SystemTime::UNIX_EPOCH.checked_sub(distance)
    } else {
        SystemTime::UNIX_EPOCH.checked_add(distance)
    };
    whole?.checked_add(nanos)
}

/// An open folder; it stays the same one whatever happens to its path.
#[derive(Debug)]
pub(in crate::files) struct OpenFolder(OwnedFd);

impl OpenFolder {
    /// Opens the folder `path`, relative to the folder `root`.
    pub(in crate::files) fn open(root: &Path, path: &Path) -> io::Result<Self> {
        walk(root, path).map(Self)
    }

    /// Iterates over the names in the folder, in no order.
    pub(in crate::files) fn names(
        &self,
    ) -> io::Result<impl Iterator<Item = io::Result<OsString>> + use<>> {
        let names = Dir::read_from(&self.0)?.map(|entry| {
            let entry = entry?;
            Ok(OsStr::from_bytes(entry.file_name().to_bytes()).to_owned())
        });
        Ok(names.filter(|name| !matches!(name, Ok(name) if name == "." || name == "..")))
    }

    /// Describes the entry `name` itself.
    pub(in crate::files) fn describe(&self, name: &OsStr) -> io::Result<Description> {
        describe_in(&self.0, name)
    }
}
