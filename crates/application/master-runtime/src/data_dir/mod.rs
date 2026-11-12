//! The master data directory: layout, permission checks and the process lock (S3-3 §1.1).
use crate::prelude::*;

use std::{
    fmt,
    fs::{self, DirBuilder, File, OpenOptions, TryLockError},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};

use id_base::SessionId;

pub(crate) use ops::{list_create_dirs, list_session_dirs, remove_tree, rename_synced};

mod ops;

const LOCK_FILE: &str = "master.lock";
const PRIVATE_DIR_MODE: u32 = 0o700;

/// A validated, locked master data directory.
///
/// Holding it keeps `master.lock` locked; the lock is released when the last clone is
/// dropped. Cloning shares the lock.
#[derive(Clone)]
pub struct DataDir {
    inner: Arc<Inner>,
}

struct Inner {
    root: PathBuf,
    // Held for its advisory lock; never read.
    _lock: File,
}

impl fmt::Debug for DataDir {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DataDir")
            .field("root", &self.inner.root)
            .finish_non_exhaustive()
    }
}

impl DataDir {
    /// Creates missing directories with mode `0700`, checks that the root, `sessions/`
    /// and `keys/` (when present) are private directories owned by this user, then takes
    /// the exclusive `master.lock`.
    ///
    /// Blocking: synchronous filesystem I/O. Async callers run it on a blocking pool.
    ///
    /// # Errors
    ///
    /// - `Invalid` on `data_dir` when `root` is not absolute.
    /// - `InsecurePermissions` when a directory is a symlink, not a directory, not owned
    ///   by the effective user, or accessible by group or others. Nothing is repaired.
    /// - `DataDirLocked` when another master holds the lock.
    /// - `Io` for other filesystem failures. Directories created before it remain.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, Error> {
        let root = root.into();
        if !root.is_absolute() {
            return Err(master_runtime_err!(
                Invalid { field: "data_dir" },
                "data directory path is not absolute"
            ));
        }
        create_private_dir(&root)?;
        let uid = effective_uid(&root)?;
        check_private_dir(&root, uid)?;
        let lock = take_lock(&root)?;
        let dir = Self {
            inner: Arc::new(Inner { root, _lock: lock }),
        };
        for path in [
            dir.sessions_dir(),
            dir.tmp_dir(),
            dir.trash_dir(),
            dir.quarantine_dir(),
        ] {
            create_private_dir(&path)?;
            check_private_dir(&path, uid)?;
        }
        let keys = dir.keys_dir();
        if fs::symlink_metadata(&keys).is_ok() {
            check_private_dir(&keys, uid)?;
        }
        Ok(dir)
    }

    /// The data directory.
    pub fn root(&self) -> &Path {
        &self.inner.root
    }

    /// `master.db`, for the binary to open the master store.
    pub fn master_db_path(&self) -> PathBuf {
        self.inner.root.join("master.db")
    }

    /// `keys/`, the file key-store backend's directory.
    pub fn keys_dir(&self) -> PathBuf {
        self.inner.root.join("keys")
    }

    pub(crate) fn sessions_dir(&self) -> PathBuf {
        self.inner.root.join("sessions")
    }

    pub(crate) fn tmp_dir(&self) -> PathBuf {
        self.inner.root.join("tmp")
    }

    pub(crate) fn trash_dir(&self) -> PathBuf {
        self.inner.root.join("trash")
    }

    pub(crate) fn quarantine_dir(&self) -> PathBuf {
        self.inner.root.join("quarantine")
    }

    /// `sessions/<id>`, derived from the id and never stored.
    pub(crate) fn session_dir(&self, session_id: SessionId) -> PathBuf {
        self.sessions_dir().join(session_id.to_string())
    }

    /// `tmp/create-<id>`, where create builds a session before the rename.
    pub(crate) fn create_dir(&self, session_id: SessionId) -> PathBuf {
        self.tmp_dir().join(format!("create-{session_id}"))
    }
}

/// `session.db` inside a session directory.
pub(crate) fn session_db(session_dir: &Path) -> PathBuf {
    session_dir.join("session.db")
}

/// Creates `path` and missing parents with mode `0700`.
pub(crate) fn create_private_dir(path: &Path) -> Result<(), Error> {
    DirBuilder::new()
        .recursive(true)
        .mode(PRIVATE_DIR_MODE)
        .create(path)
        .map_err(|source| Error::io(source, "data directory not created"))
}

fn check_private_dir(path: &Path, uid: u32) -> Result<(), Error> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|source| Error::io(source, "data directory unreadable"))?;
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != uid
        || metadata.mode() & 0o077 != 0
    {
        return Err(master_runtime_err!(
            InsecurePermissions,
            "data directory is not a private directory owned by this user"
        ));
    }
    Ok(())
}

/// Learns the effective uid from a probe file, since std exposes no `geteuid`.
fn effective_uid(root: &Path) -> Result<u32, Error> {
    let probe = root.join(format!(".uid-probe-{}", std::process::id()));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&probe)
        .map_err(|source| Error::io(source, "uid probe not created"))?;
    let uid = file
        .metadata()
        .map_err(|source| Error::io(source, "uid probe unreadable"))?
        .uid();
    drop(file);
    fs::remove_file(&probe).map_err(|source| Error::io(source, "uid probe not removed"))?;
    Ok(uid)
}

fn take_lock(root: &Path) -> Result<File, Error> {
    let path = root.join(LOCK_FILE);
    if fs::symlink_metadata(&path).is_ok_and(|metadata| !metadata.is_file()) {
        return Err(master_runtime_err!(
            InsecurePermissions,
            "master lock is not a regular file"
        ));
    }
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&path)
        .map_err(|source| Error::io(source, "master lock not opened"))?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            return Err(master_runtime_err!(
                DataDirLocked,
                "another master holds the data directory"
            ));
        }
        Err(TryLockError::Error(source)) => {
            return Err(Error::io(source, "master lock not taken"));
        }
    }
    file.set_len(0)
        .and_then(|()| writeln!(file, "{}", std::process::id()))
        .map_err(|source| Error::io(source, "master lock not written"))?;
    Ok(file)
}
