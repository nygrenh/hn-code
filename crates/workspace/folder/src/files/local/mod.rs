//! The local-filesystem `WorkspaceHandle`.
use crate::prelude::*;

use super::{
    EntryInfo, FileLimits, FileRead, Listing, ReadWindow, WalkLimits, WorkspaceHandle,
    WorkspacePath, path::GIT_DIR, walk,
};
use std::{
    ffi::OsStr,
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

/// Attempts at a fresh temporary file name before a write gives up.
const TEMP_NAME_ATTEMPTS: u32 = 16;

/// A [`WorkspaceHandle`] over a local directory. Blocking; see the trait.
pub struct LocalWorkspaceHandle {
    root: PathBuf,
    limits: FileLimits,
    temp_counter: AtomicU64,
    hidden: Option<PathBuf>,
}

/// Whether resolution follows a symlink in the final component.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Final {
    Follow,
    Keep,
}

impl LocalWorkspaceHandle {
    /// Opens the directory `root`, canonicalizing it. Blocking.
    ///
    /// # Errors
    ///
    /// `NotFound` when `root` is missing, `InvalidRequest{root}` when it is not
    /// a directory, `Io` otherwise. No side effects.
    pub fn open(root: &Path, limits: FileLimits) -> Result<Self, Error> {
        let root = fs::canonicalize(root).map_err(io_error)?;
        if !fs::metadata(&root).map_err(io_error)?.is_dir() {
            return Err(folder_err!(
                InvalidRequest { field: "root" },
                "workspace root is not a directory"
            ));
        }
        Ok(Self {
            root,
            limits,
            temp_counter: AtomicU64::new(0),
            hidden: None,
        })
    }

    /// Refuses and leaves out `directory` when it lies inside the root. Blocking.
    #[must_use]
    pub fn hiding(mut self, directory: &Path) -> Self {
        self.hidden = fs::canonicalize(directory)
            .ok()
            .filter(|real| real.starts_with(&self.root));
        self
    }

    fn reveal(&self, real: PathBuf, exists: bool) -> Result<(PathBuf, bool), Error> {
        match &self.hidden {
            Some(hidden) if real.starts_with(hidden) => {
                Err(folder_err!(PathEscape, "path leads into hidden data"))
            }
            _ => Ok((real, exists)),
        }
    }

    /// Resolves `path` to a real path inside the root, checking every existing
    /// component. Returns the path and whether it exists.
    fn resolve(&self, path: &WorkspacePath, last: Final) -> Result<(PathBuf, bool), Error> {
        let mut current = self.root.clone();
        let names: Vec<&OsStr> = path.as_path().iter().collect();
        for (index, name) in names.iter().enumerate() {
            let candidate = current.join(name);
            let is_last = index + 1 == names.len();
            match fs::symlink_metadata(&candidate) {
                Ok(meta) if meta.file_type().is_symlink() && !(is_last && last == Final::Keep) => {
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
                Err(error) => return Err(io_error(error)),
            }
        }
        self.reveal(current, true)
    }

    /// Resolves a symlink's whole chain and requires the target inside the root.
    fn confine_symlink(&self, link: &Path) -> Result<PathBuf, Error> {
        let target = fs::canonicalize(link).map_err(|error| {
            if is_missing(&error) {
                folder_err!(PathEscape, "symlink target does not exist", error)
            } else {
                io_error(error)
            }
        })?;
        let inside = target.strip_prefix(&self.root).map_err(|error| {
            folder_err!(PathEscape, "symlink leads outside the workspace", error)
        })?;
        if inside
            .components()
            .any(|part| part == Component::Normal(OsStr::new(GIT_DIR)))
        {
            return Err(folder_err!(PathEscape, "symlink leads into git metadata"));
        }
        Ok(target)
    }

    fn existing(&self, path: &WorkspacePath, last: Final) -> Result<PathBuf, Error> {
        match self.resolve(path, last)? {
            (real, true) => Ok(real),
            (_, false) => Err(folder_err!(NotFound, "workspace path does not exist")),
        }
    }

    fn existing_directory(&self, path: &WorkspacePath) -> Result<PathBuf, Error> {
        let real = self.existing(path, Final::Follow)?;
        if !fs::metadata(&real).map_err(io_error)?.is_dir() {
            return Err(folder_err!(
                InvalidRequest { field: "path" },
                "workspace path is not a directory"
            ));
        }
        Ok(real)
    }

    fn write_new(&self, target: &Path, contents: &[u8]) -> Result<(), Error> {
        let parent = target
            .parent()
            .ok_or_else(|| folder_err!(Internal, "resolved path has no parent"))?;
        let name = target
            .file_name()
            .ok_or_else(|| folder_err!(Internal, "resolved path has no file name"))?;
        fs::create_dir_all(parent).map_err(io_error)?;
        let permissions = match fs::metadata(target) {
            Ok(meta) if meta.is_dir() => {
                return Err(folder_err!(
                    InvalidRequest { field: "path" },
                    "workspace path is a directory"
                ));
            }
            Ok(meta) => Some(meta.permissions()),
            Err(error) if is_missing(&error) => None,
            Err(error) => return Err(io_error(error)),
        };
        let (temp, mut file) = self.create_temp(parent, name)?;
        let written = file
            .write_all(contents)
            .and_then(|()| match permissions {
                Some(permissions) => file.set_permissions(permissions),
                None => Ok(()),
            })
            .and_then(|()| file.sync_all())
            .and_then(|()| fs::rename(&temp, target));
        written.map_err(|error| {
            // The primary error wins; a leftover temp file is documented.
            let _cleanup = fs::remove_file(&temp);
            io_error(error)
        })
    }

    fn create_temp(&self, parent: &Path, name: &OsStr) -> Result<(PathBuf, File), Error> {
        for _attempt in 0..TEMP_NAME_ATTEMPTS {
            let serial = self.temp_counter.fetch_add(1, Ordering::Relaxed);
            let mut temp_name = std::ffi::OsString::from(".");
            temp_name.push(name);
            temp_name.push(format!(".hn-code-{}-{serial}.tmp", std::process::id()));
            let temp = parent.join(temp_name);
            match OpenOptions::new().write(true).create_new(true).open(&temp) {
                Ok(file) => return Ok((temp, file)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(io_error(error)),
            }
        }
        Err(folder_err!(Io, "no free temporary file name"))
    }
}

impl WorkspaceHandle for LocalWorkspaceHandle {
    fn root(&self) -> &Path {
        &self.root
    }

    fn limits(&self) -> FileLimits {
        self.limits
    }

    fn check_directory(&self, path: &WorkspacePath) -> Result<(), Error> {
        self.existing_directory(path).map(drop)
    }

    fn read(&self, path: &WorkspacePath, window: ReadWindow) -> Result<FileRead, Error> {
        let real = self.existing(path, Final::Follow)?;
        let mut file = File::open(&real).map_err(io_error)?;
        let metadata = file.metadata().map_err(io_error)?;
        if !metadata.is_file() {
            return Err(folder_err!(
                InvalidRequest { field: "path" },
                "workspace path is not a regular file"
            ));
        }
        let size = metadata.len();
        let offset = window.offset().min(size);
        let length = window.max_bytes().min(self.limits.max_read_bytes());
        file.seek(SeekFrom::Start(offset)).map_err(io_error)?;
        let mut bytes = Vec::new();
        file.take(length)
            .read_to_end(&mut bytes)
            .map_err(io_error)?;
        Ok(FileRead::new(bytes, offset, size))
    }

    fn write(&self, path: &WorkspacePath, contents: &[u8]) -> Result<(), Error> {
        let limit = self.limits.max_write_bytes();
        if contents.len() as u64 > limit {
            return Err(folder_err!(
                TooLarge { limit },
                "file contents exceed the write limit"
            ));
        }
        if path.is_root() {
            return Err(folder_err!(
                InvalidRequest { field: "path" },
                "workspace root is not a file"
            ));
        }
        let (target, _exists) = self.resolve(path, Final::Follow)?;
        self.write_new(&target, contents)
    }

    fn stat(&self, path: &WorkspacePath) -> Result<Option<EntryInfo>, Error> {
        let (real, exists) = self.resolve(path, Final::Keep)?;
        if !exists {
            return Ok(None);
        }
        let metadata = fs::symlink_metadata(&real).map_err(io_error)?;
        Ok(Some(EntryInfo::from_metadata(path.clone(), &metadata)))
    }

    fn walk(&self, path: &WorkspacePath, limits: WalkLimits) -> Result<Listing, Error> {
        let real = self.existing_directory(path)?;
        walk::walk(&self.root, &real, path, limits, self.hidden.as_deref())
    }
}

impl fmt::Debug for LocalWorkspaceHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocalWorkspaceHandle")
            .field("root", &self.root)
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

fn is_missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

pub(super) fn io_error(error: io::Error) -> Error {
    if is_missing(&error) {
        folder_err!(NotFound, "workspace path does not exist", error)
    } else {
        folder_err!(Io, "workspace file operation failed", error)
    }
}

const _: () = {
    const fn assert_send_sync<T: ?Sized + Send + Sync>() {}
    assert_send_sync::<LocalWorkspaceHandle>();
    assert_send_sync::<dyn WorkspaceHandle>();
};
