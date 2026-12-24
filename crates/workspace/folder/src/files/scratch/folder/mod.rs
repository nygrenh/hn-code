//! Confined access to a scratch folder on the local filesystem.
use crate::prelude::*;

use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use super::ScratchPath;
use crate::{
    OperationControl,
    files::{
        EntryKind, FileRead, Links, Tree, TreeLimits,
        confined::{Confined, locate},
        path::Folder,
    },
};

/// Entries measured between two checks of the deadline and cancellation.
const CHECK_EVERY: usize = 1024;

/// A session's scratch folder: private, and created again whenever it is missing.
///
/// **Blocking.** Every method but [`Self::new`] and [`Self::path`] does synchronous filesystem
/// I/O; async callers run it on the blocking pool. Paths are confined as those of a
/// [`crate::WorkspaceHandle`], but git repositories are ordinary folders here. No lock is
/// involved: a command that runs at the same time sees each step, and a failed write may have
/// happened in part.
///
/// Each method but [`Self::list`] and [`Self::read_part`] first creates the folder when it is
/// missing, but never the one it lies in, so a
/// deleted session does not come back. All fail with `Io` when that is not possible.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScratchFolder {
    path: PathBuf,
}

/// Where an in-place write starts.
#[derive(Clone, Copy)]
enum At {
    Replace,
    End,
    Offset(u64),
}

#[cfg(unix)]
fn create_private(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;

    fs::DirBuilder::new().mode(0o700).create(path)
}

/// A new folder inherits the access list of the private data directory.
#[cfg(not(unix))]
fn create_private(path: &Path) -> io::Result<()> {
    fs::create_dir(path)
}

impl ScratchFolder {
    /// Names the folder at the absolute `path` without touching it.
    pub const fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// Returns the path of the folder as it was given.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Creates the folder when it is missing, readable by its owner only.
    ///
    /// # Errors
    ///
    /// `NotFound` when its parent is missing, `Io` otherwise or when something else has its name.
    pub fn create(&self) -> Result<(), Error> {
        self.open().map(drop)
    }

    fn open(&self) -> Result<Confined, Error> {
        match create_private(&self.path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(folder_err!(
                    NotFound,
                    "the session's folder is missing",
                    error
                ));
            }
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                return Err(folder_err!(
                    Io,
                    "scratch folder could not be created",
                    error
                ));
            }
            _ => {}
        }
        // A command may have put a link here, which would move the root somewhere else.
        let own = fs::symlink_metadata(&self.path)
            .map_err(|error| folder_err!(Io, "scratch folder is unavailable", error))?;
        if !own.is_dir() {
            return Err(folder_err!(Io, "scratch folder is not a folder"));
        }
        Confined::open(&self.path, Folder::Scratch)
    }

    /// Finds the path below the folder that `path` names, by whichever links it gets there.
    ///
    /// # Errors
    ///
    /// As [`ScratchPath::new`]; `PathEscape` for an absolute path outside the folder.
    pub fn locate(&self, path: &Path) -> Result<ScratchPath, Error> {
        ScratchPath::new(locate(self.open()?.root(), path, Folder::Scratch)?)
    }

    /// Returns the folder's own path without links.
    ///
    /// # Errors
    ///
    /// Only the common ones.
    pub fn real_root(&self) -> Result<PathBuf, Error> {
        Ok(self.open()?.root().to_path_buf())
    }

    /// Checks that `path` is a directory, following links that stay inside.
    ///
    /// # Errors
    ///
    /// `PathEscape`, `NotFound`, `NotDirectory`, `Io`.
    pub fn check_directory(&self, path: &ScratchPath) -> Result<(), Error> {
        self.open()?.existing_directory(path.as_path()).map(drop)
    }

    /// Reads a whole regular file of at most `limit` bytes.
    ///
    /// # Errors
    ///
    /// `PathEscape`, `NotFound`, `IsDirectory`, `InvalidRequest{path}` for anything else that is
    /// not a file, `TooLarge{limit}`, `Io`.
    pub fn read_whole(&self, path: &ScratchPath, limit: u64) -> Result<FileRead, Error> {
        self.open()?.read_whole(path.as_path(), limit)
    }

    /// Returns the metadata of the entry at `path`, or of its target with [`Links::Follow`].
    ///
    /// # Errors
    ///
    /// `PathEscape`, `NotFound`, `Io`.
    pub fn metadata(&self, path: &ScratchPath, links: Links) -> Result<Metadata, Error> {
        self.open()?.metadata(path.as_path(), links)
    }

    /// Returns the path without links that `path` leads to; its end may be missing.
    ///
    /// # Errors
    ///
    /// `PathEscape`, `Io`.
    pub fn real_path(&self, path: &ScratchPath) -> Result<ScratchPath, Error> {
        path.real_in(&self.open()?)
    }

    /// Lists a directory tree completely; see [`crate::WorkspaceHandle::tree`].
    ///
    /// # Errors
    ///
    /// `PathEscape`, `NotFound`, `NotDirectory`, `Io`; `TooLarge{limit}`, `Timeout` or
    /// `Cancelled` in place of a partial list.
    pub fn tree(
        &self,
        path: &ScratchPath,
        limits: TreeLimits,
        control: &OperationControl,
    ) -> Result<Tree, Error> {
        self.open()?.tree(path.as_path(), limits, control)
    }

    /// Returns the total size of the files in the folder. Links count as themselves.
    ///
    /// # Errors
    ///
    /// `Io`, `Timeout`, `Cancelled`.
    pub fn size(&self, control: &OperationControl) -> Result<u64, Error> {
        let root = self.open()?;
        let mut pending = vec![root.root().to_path_buf()];
        let (mut total, mut seen) = (0_u64, 0_usize);
        while let Some(folder) = pending.pop() {
            control.check()?;
            let listed = match fs::read_dir(&folder) {
                Ok(listed) => listed,
                // Gone since, or closed to us; neither can be measured.
                Err(_unreadable) if folder != root.root() => continue,
                Err(error) => return Err(root.error(error)),
            };
            for entry in listed {
                seen += 1;
                if seen.is_multiple_of(CHECK_EVERY) {
                    control.check()?;
                }
                let entry = entry.map_err(|error| root.error(error))?;
                match entry.metadata() {
                    Ok(metadata) if metadata.is_dir() => pending.push(entry.path()),
                    Ok(metadata) => total = total.saturating_add(metadata.len()),
                    Err(_gone) => {}
                }
            }
        }
        Ok(total)
    }

    /// Creates or replaces a file, with its missing parent folders.
    ///
    /// # Errors
    ///
    /// `PathEscape`, `IsDirectory`, `InvalidRequest{path}` for anything else that is not a file
    /// and for a file with other hard links, `Io`. The file may then be cut or written in part.
    pub fn write(&self, path: &ScratchPath, contents: &[u8]) -> Result<(), Error> {
        self.write_in_place(path, At::Replace, contents)
    }

    /// Adds to the end of a file, creating it and its missing parent folders.
    ///
    /// # Errors
    ///
    /// As [`Self::write`].
    pub fn append(&self, path: &ScratchPath, contents: &[u8]) -> Result<(), Error> {
        self.write_in_place(path, At::End, contents)
    }

    /// Overwrites part of an existing file. A gap before `offset` reads as zeros.
    ///
    /// # Errors
    ///
    /// As [`Self::write`]; also `NotFound`.
    pub fn write_at(&self, path: &ScratchPath, offset: u64, contents: &[u8]) -> Result<(), Error> {
        self.write_in_place(path, At::Offset(offset), contents)
    }

    fn write_in_place(&self, path: &ScratchPath, at: At, contents: &[u8]) -> Result<(), Error> {
        let folder = self.open()?;
        let creates = !matches!(at, At::Offset(_));
        let (real, exists) = folder.resolve(path.as_path(), Links::Follow)?;
        if exists {
            let metadata = fs::metadata(&real).map_err(|error| folder.error(error))?;
            folder.require_file(&metadata)?;
            refuse_shared(&metadata)?;
        } else if let (true, Some(parent)) = (creates, real.parent()) {
            fs::create_dir_all(parent).map_err(|error| folder.error(error))?;
        }
        let write = || -> io::Result<()> {
            let mut file: File = OpenOptions::new()
                .write(true)
                .create(creates)
                .truncate(matches!(at, At::Replace))
                .open(&real)?;
            match at {
                At::Replace => {}
                At::End => drop(file.seek(SeekFrom::End(0))?),
                At::Offset(offset) => drop(file.seek(SeekFrom::Start(offset))?),
            }
            file.write_all(contents)
        };
        write().map_err(|error| folder.error(error))
    }

    /// Creates a folder.
    ///
    /// # Errors
    ///
    /// `Exists`, unless `exist_ok` and it is a folder; `NotFound` for a missing parent without
    /// `parents`; `PathEscape`, `Io`.
    pub fn make_folder(
        &self,
        path: &ScratchPath,
        parents: bool,
        exist_ok: bool,
    ) -> Result<(), Error> {
        let folder = self.open()?;
        let (real, exists) = folder.resolve(path.as_path(), Links::Follow)?;
        if exists {
            return if exist_ok && real.is_dir() {
                Ok(())
            } else {
                Err(folder_err!(Exists, "scratch folder path already exists"))
            };
        }
        fs::DirBuilder::new()
            .recursive(parents)
            .create(&real)
            .map_err(|error| folder.error(error))
    }

    /// Removes a file, or a link itself.
    ///
    /// # Errors
    ///
    /// `PathEscape`, `NotFound`, `IsDirectory`, `Io`.
    pub fn remove_file(&self, path: &ScratchPath) -> Result<(), Error> {
        let folder = self.open()?;
        let real = folder.existing(path.as_path(), Links::Keep)?;
        let metadata = fs::symlink_metadata(&real).map_err(|error| folder.error(error))?;
        if metadata.is_dir() {
            return Err(folder_err!(
                IsDirectory,
                "scratch folder path is a directory"
            ));
        }
        fs::remove_file(&real).map_err(|error| folder.error(error))
    }

    /// Removes an empty folder.
    ///
    /// # Errors
    ///
    /// `PathEscape`, `NotFound`, `NotDirectory`, `InvalidRequest{path}` for the scratch folder
    /// itself, `Io`, also when it is not empty.
    pub fn remove_folder(&self, path: &ScratchPath) -> Result<(), Error> {
        refuse_root(path)?;
        let folder = self.open()?;
        let real = folder.existing(path.as_path(), Links::Keep)?;
        let metadata = fs::symlink_metadata(&real).map_err(|error| folder.error(error))?;
        if EntryKind::from(&metadata) != EntryKind::Directory {
            return Err(folder_err!(
                NotDirectory,
                "scratch folder path is not a directory"
            ));
        }
        fs::remove_dir(&real).map_err(|error| folder.error(error))
    }

    /// Moves a file, link or folder, replacing a file at `to`.
    ///
    /// # Errors
    ///
    /// `PathEscape`, `NotFound`, also for a missing parent of `to`; `IsDirectory`,
    /// `InvalidRequest{path}` for the scratch folder itself, `Io`. Nothing moved then.
    pub fn rename(&self, from: &ScratchPath, to: &ScratchPath) -> Result<(), Error> {
        refuse_root(from)?;
        refuse_root(to)?;
        let folder = self.open()?;
        let source = folder.existing(from.as_path(), Links::Keep)?;
        let (target, _exists) = folder.resolve(to.as_path(), Links::Keep)?;
        fs::rename(source, target).map_err(|error| folder.error(error))
    }
}

fn refuse_root(path: &ScratchPath) -> Result<(), Error> {
    if path.is_root() {
        return Err(folder_err!(
            InvalidRequest { field: "path" },
            "the scratch folder itself stays"
        ));
    }
    Ok(())
}

/// Refuses a file that has a second name, which may lie in the project.
#[cfg(unix)]
fn refuse_shared(metadata: &Metadata) -> Result<(), Error> {
    use std::os::unix::fs::MetadataExt;
    if metadata.nlink() > 1 {
        return Err(folder_err!(
            InvalidRequest { field: "path" },
            "file has other hard links, and writing would change them too"
        ));
    }
    Ok(())
}

/// Stable Rust counts no hard links here.
#[cfg(not(unix))]
#[expect(clippy::unnecessary_wraps, reason = "the unix version may fail")]
fn refuse_shared(_metadata: &Metadata) -> Result<(), Error> {
    Ok(())
}
