//! The one place that turns a relative path into a real one inside its folder.
use crate::prelude::*;

use super::{
    EntryKind, FileRead, Links, Tree, TreeLimits,
    path::{Folder, GIT_DIR, normalize},
    tree,
};
use crate::OperationControl;
use std::{
    ffi::OsStr,
    fs::{self, File, Metadata},
    io::{self, Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
};

/// Longest path [`Confined::locate`] looks for on disk.
const MAX_LOCATED_BYTES: usize = 4096;

/// A folder that no path leaves, through links either.
#[derive(Debug)]
pub(super) struct Confined {
    folder: Folder,
    root: PathBuf,
    hidden: Option<PathBuf>,
}

impl Confined {
    /// Opens the directory `root`, canonicalizing it.
    pub(super) fn open(root: &Path, folder: Folder) -> Result<Self, Error> {
        let root = fs::canonicalize(root).map_err(|error| io_error(folder, error))?;
        let metadata = fs::metadata(&root).map_err(|error| io_error(folder, error))?;
        if !metadata.is_dir() {
            return Err(folder_err!(
                InvalidRequest { field: "root" },
                format!("{folder} root is not a directory")
            ));
        }
        Ok(Self {
            folder,
            root,
            hidden: None,
        })
    }

    pub(super) fn hide(&mut self, directory: &Path) {
        self.hidden = fs::canonicalize(directory)
            .ok()
            .filter(|real| real.starts_with(&self.root));
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    pub(super) fn hidden(&self) -> Option<&Path> {
        self.hidden.as_deref()
    }

    /// Whether listings leave the entry `real` out.
    pub(super) fn leaves_out(&self, name: &OsStr, real: &Path) -> bool {
        (self.folder == Folder::Workspace && name == OsStr::new(GIT_DIR))
            || self.hidden() == Some(real)
    }

    pub(super) fn error(&self, error: io::Error) -> Error {
        io_error(self.folder, error)
    }

    fn reveal(&self, real: PathBuf, exists: bool) -> Result<(PathBuf, bool), Error> {
        match &self.hidden {
            Some(hidden) if real.starts_with(hidden) => {
                Err(folder_err!(PathEscape, "path leads into hidden data"))
            }
            _ => Ok((real, exists)),
        }
    }

    /// Resolves the validated relative `path` to a real path inside the root, checking every
    /// existing component. Returns the path and whether it exists.
    pub(super) fn resolve(&self, path: &Path, last: Links) -> Result<(PathBuf, bool), Error> {
        let mut current = self.root.clone();
        let names: Vec<&OsStr> = path.iter().collect();
        for (index, name) in names.iter().enumerate() {
            let candidate = current.join(name);
            let is_last = index + 1 == names.len();
            match fs::symlink_metadata(&candidate) {
                Ok(meta) if meta.file_type().is_symlink() && !(is_last && last == Links::Keep) => {
                    current = self.confine_symlink(&candidate)?;
                }
                Ok(_) => current = candidate,
                Err(error) if is_missing(&error) => {
                    let mut missing = candidate;
                    for rest in names.iter().skip(index + 1) {
                        missing.push(rest);
                    }
                    return self.reveal(missing, false);
                }
                Err(error) => return Err(self.error(error)),
            }
        }
        self.reveal(current, true)
    }

    /// Resolves a symlink's whole chain and requires the target inside the root.
    fn confine_symlink(&self, link: &Path) -> Result<PathBuf, Error> {
        let folder = self.folder;
        let target = fs::canonicalize(link).map_err(|error| {
            if is_missing(&error) {
                folder_err!(PathEscape, "symlink target does not exist", error)
            } else {
                self.error(error)
            }
        })?;
        let inside = target.strip_prefix(&self.root).map_err(|error| {
            folder_err!(
                PathEscape,
                format!("symlink leads outside the {folder}"),
                error
            )
        })?;
        let git = Component::Normal(OsStr::new(GIT_DIR));
        if folder == Folder::Workspace && inside.components().any(|part| part == git) {
            return Err(folder_err!(PathEscape, "symlink leads into git metadata"));
        }
        Ok(target)
    }

    /// Where the link `link` leads, when that is inside the root and not hidden.
    pub(super) fn follow(&self, link: &Path) -> Result<PathBuf, Error> {
        let target = self.confine_symlink(link)?;
        self.reveal(target, true).map(|(real, _exists)| real)
    }

    pub(super) fn existing(&self, path: &Path, last: Links) -> Result<PathBuf, Error> {
        match self.resolve(path, last)? {
            (real, true) => Ok(real),
            (_, false) => Err(folder_err!(
                NotFound,
                format!("{} path does not exist", self.folder)
            )),
        }
    }

    pub(super) fn existing_directory(&self, path: &Path) -> Result<PathBuf, Error> {
        let real = self.existing(path, Links::Follow)?;
        let metadata = fs::metadata(&real).map_err(|error| self.error(error))?;
        if !metadata.is_dir() {
            return Err(folder_err!(
                NotDirectory,
                format!("{} path is not a directory", self.folder)
            ));
        }
        Ok(real)
    }

    /// Refuses everything but a regular file.
    pub(super) fn require_file(&self, metadata: &Metadata) -> Result<(), Error> {
        match EntryKind::from(metadata) {
            EntryKind::File => Ok(()),
            EntryKind::Directory => Err(folder_err!(
                IsDirectory,
                format!("{} path is a directory", self.folder)
            )),
            EntryKind::Symlink | EntryKind::Other => Err(folder_err!(
                InvalidRequest { field: "path" },
                format!("{} path is not a regular file", self.folder)
            )),
        }
    }

    /// Opens a regular file for reading.
    fn open_file(&self, path: &Path) -> Result<(File, Metadata), Error> {
        let real = self.existing(path, Links::Follow)?;
        // Opening a pipe would wait for a writer, so the type is checked first.
        self.require_file(&fs::metadata(&real).map_err(|error| self.error(error))?)?;
        let file = File::open(&real).map_err(|error| self.error(error))?;
        let metadata = file.metadata().map_err(|error| self.error(error))?;
        self.require_file(&metadata)?;
        Ok((file, metadata))
    }

    /// Reads at most `max_bytes` from `offset`.
    pub(super) fn read(&self, path: &Path, offset: u64, max_bytes: u64) -> Result<FileRead, Error> {
        let (mut file, metadata) = self.open_file(path)?;
        let offset = offset.min(metadata.len());
        file.seek(SeekFrom::Start(offset))
            .map_err(|error| self.error(error))?;
        let bytes = self.take(file, max_bytes)?;
        Ok(FileRead::new(bytes, offset, &metadata))
    }

    /// Reads a file whole, or refuses one of more than `limit` bytes.
    pub(super) fn read_whole(&self, path: &Path, limit: u64) -> Result<FileRead, Error> {
        let (file, metadata) = self.open_file(path)?;
        let too_large = || {
            let message = format!("file is larger than {limit} bytes");
            Err(folder_err!(TooLarge { limit }, message))
        };
        if metadata.len() > limit {
            return too_large();
        }
        // A file may have grown since, or not tell its size at all.
        let bytes = self.take(file, limit.saturating_add(1))?;
        if bytes.len() as u64 > limit {
            return too_large();
        }
        Ok(FileRead::new(bytes, 0, &metadata))
    }

    fn take(&self, file: File, max_bytes: u64) -> Result<Vec<u8>, Error> {
        let mut bytes = Vec::new();
        file.take(max_bytes)
            .read_to_end(&mut bytes)
            .map_err(|error| self.error(error))?;
        Ok(bytes)
    }

    pub(super) fn metadata(&self, path: &Path, links: Links) -> Result<Metadata, Error> {
        let real = self.existing(path, links)?;
        fs::symlink_metadata(&real).map_err(|error| self.error(error))
    }

    /// The path below the root that `path` leads to; what is missing at its end stays as it is.
    pub(super) fn real_path(&self, path: &Path) -> Result<PathBuf, Error> {
        let (real, _exists) = self.resolve(path, Links::Follow)?;
        let inside = real
            .strip_prefix(&self.root)
            .map_err(|error| folder_err!(Internal, "resolved path left its root", error))?;
        normalize(inside, self.folder)
    }

    pub(super) fn tree(
        &self,
        path: &Path,
        limits: TreeLimits,
        control: &OperationControl,
    ) -> Result<Tree, Error> {
        tree::scan(self, self.existing_directory(path)?, limits, control)
    }
}

/// The path below `root` that `path` names; see [`super::WorkspaceHandle::locate`]. Blocking.
pub(super) fn locate(root: &Path, path: &Path, folder: Folder) -> Result<PathBuf, Error> {
    if !path.is_absolute() || path.as_os_str().len() > MAX_LOCATED_BYTES {
        return normalize(path, folder);
    }
    let root = fs::canonicalize(root).map_err(|error| io_error(folder, error))?;
    let ancestors: Vec<&Path> = path.ancestors().collect();
    // The outermost folder inside the root decides, so the rest is judged like a relative path.
    // Resolved folders compare by component, whatever links, drive or `\\?\` form name them.
    for ancestor in ancestors.into_iter().rev() {
        let Ok(real) = fs::canonicalize(ancestor) else {
            continue;
        };
        if let (Ok(inside), Ok(rest)) = (real.strip_prefix(&root), path.strip_prefix(ancestor)) {
            return normalize(&inside.join(rest), folder);
        }
    }
    Err(folder_err!(
        PathEscape,
        match folder {
            Folder::Workspace => "absolute path is outside the project folder",
            Folder::Scratch => "absolute path is outside the scratch folder",
        }
    ))
}

pub(super) fn is_missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

fn io_error(folder: Folder, error: io::Error) -> Error {
    match error.kind() {
        _ if is_missing(&error) => {
            folder_err!(NotFound, format!("{folder} path does not exist"), error)
        }
        io::ErrorKind::AlreadyExists => {
            folder_err!(Exists, format!("{folder} path already exists"), error)
        }
        io::ErrorKind::IsADirectory => {
            folder_err!(IsDirectory, format!("{folder} path is a directory"), error)
        }
        _ => folder_err!(Io, format!("{folder} file operation failed"), error),
    }
}
