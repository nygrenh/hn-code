use crate::prelude::*;

use std::{
    fs::{self, File, OpenOptions},
    hash::{BuildHasher, RandomState},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime},
};

use zeroize::Zeroizing;

use crate::{
    record::{MAX_RECORD_LEN, RecordBytes},
    store::{WriteMode, sealed::Backend},
};

use permissions::{Owner, check_directory, check_file, create_private_dir};

mod permissions;

const TEMPORARY_SUFFIX: &str = ".tmp";
/// Temporaries older than this are leftovers of a crashed writer.
const STALE_TEMPORARY_AGE: Duration = Duration::from_secs(600);
/// Bounds reopening a record that keeps being replaced.
const MAX_OPEN_ATTEMPTS: usize = 32;

/// A [`KeyStore`] that keeps one file per alias in a private directory
/// (`<alias>.noise`, `<alias>.credential`, `<alias>.secret`).
///
/// On Unix the directory must be a real directory (not a symlink) owned by
/// the effective uid with mode `0700` or stricter, and every record a regular
/// file owned by that uid with mode `0600` or stricter; anything else fails
/// with [`ErrorKind::InsecurePermissions`]. Records are written to a private
/// temporary, fsynced, then renamed into place and the directory fsynced, so a
/// crash leaves either the old or the new record. Secrets are stored as
/// plaintext protected only by file permissions.
#[derive(Debug)]
pub struct FileKeyStore {
    root: PathBuf,
    owner: Owner,
    temporaries: TemporaryNames,
}

/// Per-store temporary names: a random store nonce plus a counter, so stores
/// sharing a directory, in this or another process, rarely collide.
#[derive(Debug)]
struct TemporaryNames {
    nonce: u64,
    counter: AtomicU64,
}

impl TemporaryNames {
    fn new() -> Self {
        // RandomState keys are random per process and distinct per call.
        let nonce = RandomState::new().hash_one(std::process::id());
        Self {
            nonce,
            counter: AtomicU64::new(0),
        }
    }

    fn path(&self, root: &Path, stem: &str) -> PathBuf {
        let counter = self.counter.fetch_add(1, Ordering::Relaxed);
        root.join(format!(
            ".{stem}.{:016x}.{counter}{TEMPORARY_SUFFIX}",
            self.nonce
        ))
    }
}

impl FileKeyStore {
    /// Opens the store at `root`, creating missing directories with mode `0700`.
    ///
    /// Blocking: performs synchronous filesystem I/O (directory creation, a
    /// probe file to learn the effective uid, removal of stale temporaries).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InsecurePermissions`] when `root` (or a created ancestor)
    /// is a symlink, not a directory, not owned by the effective uid, or
    /// accessible by group or others. Existing permissions are never widened
    /// or repaired. [`ErrorKind::Io`] for filesystem failures; directories
    /// created before the failure remain.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, Error> {
        let root = root.into();
        create_private_dir(&root)?;
        let temporaries = TemporaryNames::new();
        let owner = Owner::probe(&root, &temporaries.path(&root, "probe"))?;
        check_directory(&root, &owner)?;
        let store = Self {
            root,
            owner,
            temporaries,
        };
        store.remove_stale_temporaries()?;
        Ok(store)
    }

    /// The store directory.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path(&self, alias: &KeyAlias) -> PathBuf {
        self.root
            .join(format!("{alias}.{}", alias.kind().file_suffix()))
    }

    fn remove_stale_temporaries(&self) -> Result<(), Error> {
        let now = SystemTime::now();
        let mut removed = false;
        for entry in fs::read_dir(&self.root).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !(name.starts_with('.') && name.ends_with(TEMPORARY_SUFFIX)) {
                continue;
            }
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                // Another store finished with its temporary after it was listed.
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(io_error(error)),
            };
            let age = metadata
                .modified()
                .ok()
                .and_then(|modified| now.duration_since(modified).ok());
            if metadata.is_file() && age.is_some_and(|age| age >= STALE_TEMPORARY_AGE) {
                match fs::remove_file(entry.path()) {
                    Ok(()) => removed = true,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(io_error(error)),
                }
            }
        }
        if removed {
            sync_directory(&self.root).map_err(io_error)?;
        }
        Ok(())
    }

    /// Opens a record whose checked metadata belongs to the opened file.
    fn open_record(&self, path: &Path) -> Result<File, Error> {
        for _attempt in 0..MAX_OPEN_ATTEMPTS {
            let metadata = fs::symlink_metadata(path).map_err(record_error)?;
            check_file(&metadata, &self.owner)?;
            if metadata.len() > MAX_RECORD_LEN as u64 {
                return Err(key_store_err!(
                    InvalidData,
                    "key-store record exceeds the size limit"
                ));
            }
            let file = File::open(path).map_err(record_error)?;
            // A concurrent replace swaps the file; check the new one from the start.
            if permissions::is_same_file(&metadata, &file.metadata().map_err(io_error)?) {
                return Ok(file);
            }
        }
        Err(key_store_err!(
            InsecurePermissions,
            "key-store record changed while opening"
        ))
    }

    fn create_temporary(&self, alias: &KeyAlias) -> Result<(PathBuf, File), Error> {
        for _attempt in 0..32 {
            let path = self.temporaries.path(&self.root, alias.as_str());
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            permissions::private_file_options(&mut options);
            match options.open(&path) {
                Ok(file) => return Ok((path, file)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(io_error(error)),
            }
        }
        Err(key_store_err!(
            Io,
            "unable to allocate a key-store temporary file"
        ))
    }

    fn publish(
        &self,
        temporary: &Path,
        file: File,
        bytes: &[u8],
        target: &Path,
        mode: WriteMode,
    ) -> Result<(), Error> {
        let mut file = file;
        file.write_all(bytes).map_err(io_error)?;
        file.sync_all().map_err(io_error)?;
        drop(file);
        match mode {
            WriteMode::Replace => fs::rename(temporary, target).map_err(io_error)?,
            WriteMode::CreateNew => {
                // hard_link refuses an existing target, so creation never clobbers.
                match fs::hard_link(temporary, target) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        return Err(key_store_err!(
                            AlreadyExists,
                            "key-store record already exists",
                            error
                        ));
                    }
                    Err(error) => return Err(io_error(error)),
                }
                fs::remove_file(temporary).map_err(io_error)?;
            }
        }
        sync_directory(&self.root).map_err(io_error)
    }
}

impl Backend for FileKeyStore {
    fn read_record(&self, alias: &KeyAlias) -> Result<RecordBytes, Error> {
        check_directory(&self.root, &self.owner)?;
        let file = self.open_record(&self.path(alias))?;
        let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_RECORD_LEN));
        file.take(MAX_RECORD_LEN as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(io_error)?;
        if bytes.len() > MAX_RECORD_LEN {
            return Err(key_store_err!(
                InvalidData,
                "key-store record exceeds the size limit"
            ));
        }
        Ok(bytes)
    }

    fn write_record(&self, alias: &KeyAlias, bytes: &[u8], mode: WriteMode) -> Result<(), Error> {
        if bytes.len() > MAX_RECORD_LEN {
            return Err(key_store_err!(
                InvalidData,
                "key-store record exceeds the size limit"
            ));
        }
        check_directory(&self.root, &self.owner)?;
        let target = self.path(alias);
        let (temporary, file) = self.create_temporary(alias)?;
        let result = self.publish(&temporary, file, bytes, &target, mode);
        if result.is_err() {
            // Best effort: a leftover temporary is removed as stale on a later open.
            let _cleanup = fs::remove_file(&temporary);
        }
        result
    }

    fn delete_record(&self, alias: &KeyAlias) -> Result<(), Error> {
        check_directory(&self.root, &self.owner)?;
        match fs::remove_file(self.path(alias)) {
            Ok(()) => sync_directory(&self.root).map_err(io_error),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Err(key_store_err!(NotFound, "key-store alias not found", error))
            }
            Err(error) => Err(io_error(error)),
        }
    }

    fn list_records(&self) -> Result<Vec<KeyAlias>, Error> {
        check_directory(&self.root, &self.owner)?;
        let mut aliases = Vec::new();
        for entry in fs::read_dir(&self.root).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Some((stem, suffix)) = name.rsplit_once('.') else {
                continue;
            };
            // Temporaries start with a dot and never parse as an alias.
            if let Ok(alias) = KeyAlias::parse(stem)
                && alias.kind().file_suffix() == suffix
            {
                aliases.push(alias);
            }
        }
        Ok(aliases)
    }
}

impl KeyStore for FileKeyStore {}

#[cfg(unix)]
pub(crate) fn sync_directory(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

#[cfg(not(unix))]
pub(crate) fn sync_directory(_path: &Path) -> io::Result<()> {
    // std has no portable directory fsync off Unix.
    Ok(())
}

fn record_error(error: io::Error) -> Error {
    if error.kind() == io::ErrorKind::NotFound {
        key_store_err!(NotFound, "key-store alias not found", error)
    } else {
        io_error(error)
    }
}

pub(crate) fn io_error(error: io::Error) -> Error {
    key_store_err!(Io, "key-store filesystem operation failed", error)
}
