//! Reading a scratch folder for display, while scripts and commands may change it.
use crate::prelude::*;

use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime},
};

use super::{ScratchFolder, ScratchPath};
use crate::{
    OperationControl,
    files::{
        EntryKind, FileRead, FileStamp, Links, ReadWindow,
        beneath::{self, Description, OpenFolder},
        confined::{Confined, is_missing},
        path::Folder,
    },
};

/// Names read between two checks of the deadline and cancellation.
const CHECK_EVERY: usize = 1024;
/// How often a read starts again because the file changed under it.
const ATTEMPTS: usize = 5;
/// Longer than one tick of a filesystem's clock: within a tick, a change may leave no trace.
const SETTLED: Duration = Duration::from_millis(20);

/// One entry of a folder listing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScratchEntry {
    name: OsString,
    kind: EntryKind,
    is_link: bool,
    size: u64,
    modified: Option<SystemTime>,
}

impl ScratchEntry {
    /// Returns the name.
    pub fn name(&self) -> &OsStr {
        &self.name
    }

    /// Returns the type; for a link that leads to another entry of the scratch folder, the
    /// type of that one.
    pub const fn kind(&self) -> EntryKind {
        self.kind
    }

    /// Returns whether the entry itself is a symbolic link.
    pub const fn is_link(&self) -> bool {
        self.is_link
    }

    /// Returns the size in bytes, of the same entry as the type.
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// Returns when the contents last changed, where the filesystem keeps it.
    pub const fn modified(&self) -> Option<SystemTime> {
        self.modified
    }
}

/// Part of a folder listing, in the byte order of the names.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ScratchListing {
    entries: Vec<ScratchEntry>,
    has_more: bool,
}

impl ScratchListing {
    /// Returns the entries.
    pub fn entries(&self) -> &[ScratchEntry] {
        &self.entries
    }

    /// Returns whether entries follow after the last one.
    pub const fn has_more(&self) -> bool {
        self.has_more
    }
}

impl ScratchFolder {
    /// Opens the folder for reading only; a missing one stays missing.
    fn view(&self) -> Result<Option<Confined>, Error> {
        let own = match fs::symlink_metadata(self.path()) {
            Ok(own) => own,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(folder_err!(Io, "scratch folder is unavailable", error));
            }
        };
        if own.is_symlink() {
            return Err(folder_err!(
                PathEscape,
                "a symlink replaced the scratch folder"
            ));
        }
        if !own.is_dir() {
            return Err(folder_err!(NotDirectory, "scratch folder is not a folder"));
        }
        Confined::open(self.path(), Folder::Scratch).map(Some)
    }

    /// Lists at most `limit` entries of one folder whose names come after the encoded bytes of
    /// the name `after`. A missing scratch folder is empty and is not created.
    ///
    /// Every entry that is there from the first page to the last is listed once. A link that
    /// leads nowhere or out of the folder is listed as a link.
    ///
    /// # Errors
    ///
    /// `PathEscape`, `NotFound`, `NotDirectory`, `Io`, `Timeout`, `Cancelled`. No side effects.
    pub fn list(
        &self,
        path: &ScratchPath,
        after: Option<&[u8]>,
        limit: usize,
        control: &OperationControl,
    ) -> Result<ScratchListing, Error> {
        control.check()?;
        let Some(root) = self.view()? else {
            return if path.is_root() {
                Ok(ScratchListing::default())
            } else {
                Err(missing())
            };
        };
        let real = inside(&root, &root.existing_directory(path.as_path())?)?;
        let folder =
            OpenFolder::open(root.root(), &real).map_err(|error| open_error(&root, error))?;
        let mut after = after.map(<[u8]>::to_vec);
        loop {
            let (names, has_more) = next_names(&root, &folder, after.as_deref(), limit, control)?;
            after = names.last().map(|name| name.as_encoded_bytes().to_vec());
            let mut entries = Vec::with_capacity(names.len());
            for name in names {
                control.check()?;
                match folder.describe(&name) {
                    Ok(own) => entries.push(entry(&root, &real, name, own)),
                    // Removed since its name was read.
                    Err(error) if is_missing(&error) => {}
                    Err(error) => return Err(root.error(error)),
                }
            }
            // An empty part has no last name to go on from.
            if !entries.is_empty() || !has_more {
                return Ok(ScratchListing { entries, has_more });
            }
        }
    }

    /// Reads a window of a regular file as it was at one moment. The offset is clamped to
    /// the end of the file.
    ///
    /// The bytes belong to the version that the returned stamp names: two parts with equal
    /// stamps come from the same contents, as far as the filesystem records changes. Writes
    /// through a memory map may be recorded late. May sleep a few milliseconds.
    ///
    /// # Errors
    ///
    /// `Changed` when the file does not stop changing, `PathEscape`, `NotFound`, `IsDirectory`,
    /// `InvalidRequest{path}` for anything else that is not a file, `Io`, `Timeout`, `Cancelled`. No side effects.
    pub fn read_part(
        &self,
        path: &ScratchPath,
        window: ReadWindow,
        control: &OperationControl,
    ) -> Result<FileRead, Error> {
        for _attempt in 0..ATTEMPTS {
            control.check()?;
            let root = self.view()?.ok_or_else(missing)?;
            if let Some(read) = read_once(&root, path, window)? {
                return Ok(read);
            }
            thread::sleep(SETTLED);
        }
        Err(folder_err!(Changed, "file keeps changing"))
    }
}

fn missing() -> Error {
    folder_err!(NotFound, "scratch folder path does not exist")
}

fn inside(root: &Confined, real: &Path) -> Result<PathBuf, Error> {
    real.strip_prefix(root.root())
        .map(Path::to_path_buf)
        .map_err(|error| folder_err!(Internal, "resolved path left its root", error))
}

/// A link here was put in place after the path was checked.
fn open_error(root: &Confined, error: io::Error) -> Error {
    #[cfg(unix)]
    if error.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error()) {
        return folder_err!(PathEscape, "path became a symlink", error);
    }
    root.error(error)
}

/// The `limit` smallest names above `after`, in order, and whether there are more.
fn next_names(
    root: &Confined,
    folder: &OpenFolder,
    after: Option<&[u8]>,
    limit: usize,
    control: &OperationControl,
) -> Result<(Vec<OsString>, bool), Error> {
    let mut kept: BTreeMap<Vec<u8>, OsString> = BTreeMap::new();
    let mut has_more = false;
    let names = folder.names().map_err(|error| root.error(error))?;
    for (seen, name) in names.enumerate() {
        if seen.is_multiple_of(CHECK_EVERY) {
            control.check()?;
        }
        let name = name.map_err(|error| root.error(error))?;
        let key = name.as_encoded_bytes();
        if after.is_some_and(|after| key <= after) {
            continue;
        }
        kept.insert(key.to_vec(), name);
        // Never more than a page in memory, however large the folder is.
        if kept.len() > limit {
            kept.pop_last();
            has_more = true;
        }
    }
    Ok((kept.into_values().collect(), has_more))
}

fn entry(root: &Confined, folder: &Path, name: OsString, own: Description) -> ScratchEntry {
    let is_link = own.kind == EntryKind::Symlink;
    let target = || {
        let real = root.follow(&root.root().join(folder).join(&name)).ok()?;
        beneath::describe(root.root(), &inside(root, &real).ok()?).ok()
    };
    let shown = if is_link {
        target().unwrap_or(own)
    } else {
        own
    };
    ScratchEntry {
        name,
        kind: shown.kind,
        is_link,
        size: shown.size,
        modified: shown.modified,
    }
}

/// Reads the window, or returns `None` when the file changed meanwhile or just before.
fn read_once(
    root: &Confined,
    path: &ScratchPath,
    window: ReadWindow,
) -> Result<Option<FileRead>, Error> {
    let real = root.existing(path.as_path(), Links::Follow)?;
    root.require_file(&fs::metadata(&real).map_err(|error| root.error(error))?)?;
    let mut file = beneath::open_file(root.root(), &inside(root, &real)?)
        .map_err(|error| open_error(root, error))?;
    let before = file.metadata().map_err(|error| root.error(error))?;
    root.require_file(&before)?;
    let offset = window.offset().min(before.len());
    let wanted = window.max_bytes().min(before.len() - offset);
    let mut bytes = Vec::new();
    file.seek(SeekFrom::Start(offset))
        .and_then(|_start| (&mut file).take(wanted).read_to_end(&mut bytes))
        .map_err(|error| root.error(error))?;
    let after = FileStamp::from(&file.metadata().map_err(|error| root.error(error))?);
    let same = after == FileStamp::from(&before) && bytes.len() as u64 == wanted;
    let settled = !after.is_younger_than(SETTLED);
    Ok((same && settled).then(|| FileRead::new(bytes, offset, &before)))
}
