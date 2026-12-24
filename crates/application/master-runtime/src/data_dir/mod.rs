//! The master data directory: layout, permission checks and the process lock (S3-3 §1.1).
use crate::prelude::*;

use std::{
    fmt,
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use id_base::SessionId;

pub(crate) use ops::{list_create_dirs, list_session_dirs, remove_tree, rename_synced};

mod ops;
mod private;

const LOCK_FILE: &str = "master.lock";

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
    // Holds the advisory lock.
    lock: File,
}

impl Drop for Inner {
    // Closing is not enough: a child being spawned briefly shares the descriptor.
    fn drop(&mut self) {
        // A failed unlock still releases once every descriptor closes.
        match self.lock.unlock() {
            Ok(()) | Err(_) => {}
        }
    }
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
    /// the exclusive `master.lock`. Off unix the directories inherit the parent's ACL and
    /// only their type is checked.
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
        let owner = private::owner(&root)?;
        check_private_dir(&root, owner)?;
        let lock = take_lock(&root)?;
        let dir = Self {
            inner: Arc::new(Inner { root, lock }),
        };
        for path in [
            dir.sessions_dir(),
            dir.tmp_dir(),
            dir.trash_dir(),
            dir.quarantine_dir(),
        ] {
            create_private_dir(&path)?;
            check_private_dir(&path, owner)?;
        }
        let keys = dir.keys_dir();
        if fs::symlink_metadata(&keys).is_ok() {
            check_private_dir(&keys, owner)?;
        }
        Ok(dir)
    }

    /// The data directory.
    pub fn root(&self) -> &Path {
        &self.inner.root
    }

    /// Whether `master.lock` at its path is still the file this value holds locked.
    ///
    /// `false` means the directory was moved, deleted or replaced: its paths may belong to
    /// another master and must not be used any more. Off unix only a missing file is seen,
    /// because Windows does not rename a directory with open files.
    ///
    /// Blocking: synchronous filesystem I/O. Async callers run it on a blocking pool. The
    /// answer holds for the moment it is given.
    ///
    /// # Errors
    ///
    /// `Io` when the file cannot be inspected; nothing is known then.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub fn holds_lock_path(&self) -> Result<bool, Error> {
        let unreadable = |source| Error::io(source, "master lock not inspected");
        match fs::symlink_metadata(self.inner.root.join(LOCK_FILE)) {
            Ok(found) => {
                let held = self.inner.lock.metadata().map_err(unreadable)?;
                Ok(private::is_same_file(&held, &found))
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(unreadable(error)),
        }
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

/// The scratch folder inside a session directory.
pub(crate) fn scratch_dir(session_dir: &Path) -> PathBuf {
    session_dir.join("scratch")
}

/// Creates `path` and missing parents with mode `0700`.
pub(crate) fn create_private_dir(path: &Path) -> Result<(), Error> {
    private::dir_builder()
        .recursive(true)
        .create(path)
        .map_err(|source| Error::io(source, "data directory not created"))
}

fn check_private_dir(path: &Path, owner: private::Owner) -> Result<(), Error> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|source| Error::io(source, "data directory unreadable"))?;
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || !private::is_private(&metadata, owner)
    {
        let shown = path.display();
        let message = if metadata.file_type().is_symlink() || !metadata.is_dir() {
            format!("{shown} is not a plain directory; choose another data directory")
        } else {
            format!(
                "{shown} is not private to you{}; run `chmod 700 {shown}` or choose another \
                 data directory",
                private::mode_note(&metadata)
            )
        };
        return Err(master_runtime_err!(InsecurePermissions, message));
    }
    Ok(())
}

fn take_lock(root: &Path) -> Result<File, Error> {
    let path = root.join(LOCK_FILE);
    if fs::symlink_metadata(&path).is_ok_and(|metadata| !metadata.is_file()) {
        return Err(master_runtime_err!(
            InsecurePermissions,
            "master lock is not a regular file"
        ));
    }
    let mut file = private::owner_only(
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false),
    )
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropping_releases_the_lock_while_the_descriptor_is_shared() {
        let root = tempfile::tempdir().expect("temp dir");
        let path = root.path().join("data");
        let dir = DataDir::open(&path).expect("open");
        // As a forked child holds it until exec.
        let shared = dir.inner.lock.try_clone().expect("duplicate");
        drop(dir);
        DataDir::open(&path).expect("reopen");
        drop(shared);
    }

    #[test]
    fn the_lock_path_is_held_until_the_directory_is_gone() {
        let root = tempfile::tempdir().expect("temp dir");
        let path = root.path().join("data");
        let dir = DataDir::open(&path).expect("open");
        assert!(dir.holds_lock_path().expect("inspect"));
        fs::remove_file(path.join(LOCK_FILE)).expect("remove");
        assert!(!dir.holds_lock_path().expect("inspect"));
    }

    #[cfg(unix)]
    #[test]
    fn another_directory_at_the_path_is_not_held() {
        let root = tempfile::tempdir().expect("temp dir");
        let path = root.path().join("data");
        let moved = root.path().join("moved");
        let old = DataDir::open(&path).expect("open");
        fs::rename(&path, &moved).expect("move");
        assert!(!old.holds_lock_path().expect("inspect"));
        let new = DataDir::open(&path).expect("open again");
        assert!(!old.holds_lock_path().expect("inspect"));
        assert!(new.holds_lock_path().expect("inspect"));
        drop(new);
        fs::remove_dir_all(&path).expect("remove");
        fs::write(&path, "a file").expect("write");
        assert!(!old.holds_lock_path().expect("inspect"));
        fs::remove_file(&path).expect("remove");
        fs::rename(&moved, &path).expect("move back");
        assert!(old.holds_lock_path().expect("inspect"));
    }

    #[cfg(unix)]
    #[test]
    fn a_lock_that_cannot_be_inspected_is_an_error_not_a_loss() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().expect("temp dir");
        let path = root.path().join("data");
        let dir = DataDir::open(&path).expect("open");
        let mode = |mode| fs::set_permissions(&path, fs::Permissions::from_mode(mode));
        mode(0o000).expect("close");
        // Root reads it anyway.
        let blocked = fs::read_dir(&path).is_err();
        let inspected = dir.holds_lock_path();
        mode(0o700).expect("open up");
        assert_eq!(inspected.is_err(), blocked);
        assert!(dir.holds_lock_path().expect("inspect"));
    }
}
