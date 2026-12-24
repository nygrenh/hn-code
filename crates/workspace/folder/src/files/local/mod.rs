//! The local-filesystem `WorkspaceHandle`.
use crate::prelude::*;

use super::{
    EntryInfo, FileLimits, FileRead, FileStamp, Links, Listing, ReadWindow, Tree, TreeLimits,
    WalkLimits, WorkspaceHandle, WorkspacePath,
    confined::{Confined, is_missing},
    path::Folder,
    walk,
};
use crate::OperationControl;
use std::{
    ffi::OsStr,
    fmt,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

/// Attempts at a fresh temporary file name before a write gives up.
const TEMP_NAME_ATTEMPTS: u32 = 16;

/// A [`WorkspaceHandle`] over a local directory. Blocking; see the trait.
pub struct LocalWorkspaceHandle {
    folder: Confined,
    limits: FileLimits,
    temp_counter: AtomicU64,
}

impl LocalWorkspaceHandle {
    /// Opens the directory `root`, canonicalizing it. Blocking.
    ///
    /// # Errors
    ///
    /// `NotFound` when `root` is missing, `InvalidRequest{root}` when it is not
    /// a directory, `Io` otherwise. No side effects.
    pub fn open(root: &Path, limits: FileLimits) -> Result<Self, Error> {
        Ok(Self {
            folder: Confined::open(root, Folder::Workspace)?,
            limits,
            temp_counter: AtomicU64::new(0),
        })
    }

    /// Refuses and leaves out `directory` when it lies inside the root. Blocking.
    #[must_use]
    pub fn hiding(mut self, directory: &Path) -> Self {
        self.folder.hide(directory);
        self
    }

    fn write_new(&self, target: &Path, contents: &[u8]) -> Result<FileStamp, Error> {
        let parent = target
            .parent()
            .ok_or_else(|| folder_err!(Internal, "resolved path has no parent"))?;
        let name = target
            .file_name()
            .ok_or_else(|| folder_err!(Internal, "resolved path has no file name"))?;
        fs::create_dir_all(parent).map_err(|error| self.folder.error(error))?;
        let permissions = match fs::metadata(target) {
            Ok(meta) if meta.is_dir() => {
                return Err(folder_err!(IsDirectory, "workspace path is a directory"));
            }
            Ok(meta) => Some(meta.permissions()),
            Err(error) if is_missing(&error) => None,
            Err(error) => return Err(self.folder.error(error)),
        };
        let (temp, mut file) = self.create_temp(parent, name)?;
        let written = file
            .write_all(contents)
            .and_then(|()| match permissions {
                Some(permissions) => file.set_permissions(permissions),
                None => Ok(()),
            })
            .and_then(|()| file.sync_all())
            .and_then(|()| fs::rename(&temp, target))
            // Read from the open file, so another writer's version is never taken for ours.
            .and_then(|()| file.metadata());
        match written {
            Ok(metadata) => Ok(FileStamp::from(&metadata)),
            Err(error) => {
                // The primary error wins; a leftover temp file is documented.
                let _cleanup = fs::remove_file(&temp);
                Err(self.folder.error(error))
            }
        }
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
                Err(error) => return Err(self.folder.error(error)),
            }
        }
        Err(folder_err!(Io, "no free temporary file name"))
    }
}

impl WorkspaceHandle for LocalWorkspaceHandle {
    fn root(&self) -> &Path {
        self.folder.root()
    }

    fn limits(&self) -> FileLimits {
        self.limits
    }

    fn check_directory(&self, path: &WorkspacePath) -> Result<(), Error> {
        self.folder.existing_directory(path.as_path()).map(drop)
    }

    fn read(&self, path: &WorkspacePath, window: ReadWindow) -> Result<FileRead, Error> {
        let length = window.max_bytes().min(self.limits.max_read_bytes());
        self.folder.read(path.as_path(), window.offset(), length)
    }

    fn read_whole(&self, path: &WorkspacePath, limit: u64) -> Result<FileRead, Error> {
        self.folder.read_whole(path.as_path(), limit)
    }

    fn write(&self, path: &WorkspacePath, contents: &[u8]) -> Result<FileStamp, Error> {
        let limit = self.limits.max_write_bytes();
        if contents.len() as u64 > limit {
            return Err(folder_err!(
                TooLarge { limit },
                "file contents exceed the write limit"
            ));
        }
        if path.is_root() {
            return Err(folder_err!(IsDirectory, "workspace root is not a file"));
        }
        let (target, _exists) = self.folder.resolve(path.as_path(), Links::Follow)?;
        self.write_new(&target, contents)
    }

    fn stat(&self, path: &WorkspacePath) -> Result<Option<EntryInfo>, Error> {
        let (real, exists) = self.folder.resolve(path.as_path(), Links::Keep)?;
        if !exists {
            return Ok(None);
        }
        let metadata = fs::symlink_metadata(&real).map_err(|error| self.folder.error(error))?;
        Ok(Some(EntryInfo::from_metadata(path.clone(), &metadata)))
    }

    fn metadata(&self, path: &WorkspacePath, links: Links) -> Result<Metadata, Error> {
        self.folder.metadata(path.as_path(), links)
    }

    fn real_path(&self, path: &WorkspacePath) -> Result<WorkspacePath, Error> {
        path.real_in(&self.folder)
    }

    fn walk(&self, path: &WorkspacePath, limits: WalkLimits) -> Result<Listing, Error> {
        let real = self.folder.existing_directory(path.as_path())?;
        walk::walk(&self.folder, &real, path, limits)
    }

    fn tree(
        &self,
        path: &WorkspacePath,
        limits: TreeLimits,
        control: &OperationControl,
    ) -> Result<Tree, Error> {
        self.folder.tree(path.as_path(), limits, control)
    }
}

impl fmt::Debug for LocalWorkspaceHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocalWorkspaceHandle")
            .field("folder", &self.folder)
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

const _: () = {
    const fn assert_send_sync<T: ?Sized + Send + Sync>() {}
    assert_send_sync::<LocalWorkspaceHandle>();
    assert_send_sync::<dyn WorkspaceHandle>();
};
