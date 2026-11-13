use crate::prelude::*;

use std::{
    fmt,
    fs::{self, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    sync::Arc,
};

use blobs::{BlobInfo, PutExpect};
use id_base::{ItemId, ToolCallId};

use crate::{
    fsops::{ensure_private_dir, io_error, real_dir, remove_file_if_present, sync_dir},
    shared::{Shared, SpoolAccounting},
    store::ops,
};

/// Names a spool file `logs/<key>.out`: a tool call or work item id.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SpoolKey([u8; 16]);

impl From<ToolCallId> for SpoolKey {
    fn from(id: ToolCallId) -> Self {
        Self(id.into_bytes())
    }
}

impl From<ItemId> for SpoolKey {
    fn from(id: ItemId) -> Self {
        Self(id.into_bytes())
    }
}

impl fmt::Display for SpoolKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&ToolCallId::from_bytes(self.0), formatter)
    }
}

/// Live spool of a running process's output.
///
/// Appends are capped at [`FsLimits::max_spool_bytes`]; bytes beyond the cap
/// are dropped and [`Self::truncated`] turns true. Appends are not fsynced.
/// On completion [`Self::into_blob`] hashes and publishes the spool as a blob;
/// the caller then commits the referencing event and calls [`Self::discard`].
#[derive(Clone)]
pub struct Spool {
    shared: Arc<Shared>,
    key: SpoolKey,
    inner: Arc<SpoolAccounting>,
}

impl fmt::Debug for Spool {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Spool")
            .field("key", &self.key)
            .field("written", &self.written())
            .field("truncated", &self.truncated())
            .finish()
    }
}

impl Spool {
    /// Returns the spool's key.
    pub const fn key(&self) -> SpoolKey {
        self.key
    }

    /// Returns the bytes kept so far.
    pub fn written(&self) -> u64 {
        self.inner.bytes.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Returns whether output beyond the cap was dropped.
    pub fn truncated(&self) -> bool {
        self.inner
            .truncated
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Appends `data`, keeping only what fits under the cap; returns the
    /// bytes kept in total.
    ///
    /// # Errors
    /// [`ErrorKind::Io`] on write failure; [`ErrorKind::Busy`] or
    /// [`ErrorKind::Internal`] from the blocking pool. Dropping the future
    /// stops the wait; an append already started completes.
    pub async fn append(&self, data: Vec<u8>) -> Result<u64, Error> {
        let inner = Arc::clone(&self.inner);
        self.shared
            .blocking("blobs.spool_append", move |shared| {
                let _append = inner
                    .append_lock
                    .lock()
                    .map_err(|_poisoned| blobs_fs_err!(Internal, "spool lock is poisoned"))?;
                let mut file = inner
                    .file
                    .lock()
                    .map_err(|_poisoned| blobs_fs_err!(Internal, "spool lock is poisoned"))?;
                let have = inner.bytes.load(std::sync::atomic::Ordering::Acquire);
                let room = shared.limits.max_spool_bytes().saturating_sub(have);
                let keep = usize::try_from(room).map_or(data.len(), |room| room.min(data.len()));
                if keep < data.len() {
                    inner
                        .truncated
                        .store(true, std::sync::atomic::Ordering::Release);
                }
                if let Some(kept) = data.get(..keep) {
                    file.write_all(kept).map_err(io_error)?;
                }
                let total = have.saturating_add(keep as u64);
                inner
                    .bytes
                    .store(total, std::sync::atomic::Ordering::Release);
                Ok(total)
            })
            .await
    }

    /// Reads the last `max` bytes (or fewer) of the spool.
    ///
    /// # Errors
    /// [`ErrorKind::NotFound`] when the spool was discarded; otherwise as
    /// [`Self::append`].
    pub async fn tail(&self, max: usize) -> Result<Vec<u8>, Error> {
        let key = self.key;
        let inner = Arc::clone(&self.inner);
        self.shared
            .blocking("blobs.spool_tail", move |shared| {
                let _append = inner
                    .append_lock
                    .lock()
                    .map_err(|_poisoned| blobs_fs_err!(Internal, "spool lock is poisoned"))?;
                if !real_dir(&shared.layout.logs_dir())? {
                    return Err(blobs_fs_err!(NotFound, "spool not found"));
                }
                let path = shared.layout.spool_path(key);
                let Some(length) = crate::fsops::regular_file_len(&path)? else {
                    return Err(blobs_fs_err!(NotFound, "spool not found"));
                };
                let mut file = fs::File::open(path).map_err(io_error)?;
                let take = length.min(max as u64);
                file.seek(SeekFrom::Start(length - take))
                    .map_err(io_error)?;
                let mut bytes = Vec::new();
                file.take(take).read_to_end(&mut bytes).map_err(io_error)?;
                Ok(bytes)
            })
            .await
    }

    /// Publishes the spool's current content as a blob in the same session.
    ///
    /// The spool file is kept until [`Self::discard`], so a crash before the
    /// referencing commit loses nothing.
    ///
    /// # Errors
    /// As [`BlobStore::put_file`](blobs::BlobStore::put_file).
    pub async fn into_blob(&self) -> Result<BlobInfo, Error> {
        let key = self.key;
        let inner = Arc::clone(&self.inner);
        self.shared
            .blocking("blobs.spool_publish", move |shared| {
                let _append = inner
                    .append_lock
                    .lock()
                    .map_err(|_poisoned| blobs_fs_err!(Internal, "spool lock is poisoned"))?;
                let source = shared.layout.spool_path(key);
                let cap = shared.limits.max_spool_bytes();
                ops::put_file(shared, &source, PutExpect::up_to(cap))
            })
            .await
    }

    /// Removes the spool file; idempotent.
    ///
    /// # Errors
    /// [`ErrorKind::Io`] on removal failure.
    pub async fn discard(&self) -> Result<(), Error> {
        let key = self.key;
        let inner = Arc::clone(&self.inner);
        self.shared
            .blocking("blobs.spool_discard", move |shared| {
                let _append = inner
                    .append_lock
                    .lock()
                    .map_err(|_poisoned| blobs_fs_err!(Internal, "spool lock is poisoned"))?;
                if !real_dir(&shared.layout.logs_dir())? {
                    shared.remove_spool_accounting(key)?;
                    return Ok(());
                }
                remove_file_if_present(&shared.layout.spool_path(key))?;
                shared.remove_spool_accounting(key)?;
                sync_dir(&shared.layout.logs_dir())
            })
            .await
    }
}

impl FileBlobStore {
    /// Opens the spool for `key`, creating it (mode 0600) or reattaching to
    /// one left by a crashed run.
    ///
    /// # Errors
    /// [`ErrorKind::Io`] or [`ErrorKind::InvalidRoot`] on filesystem failure,
    /// plus pool errors.
    pub async fn open_spool(&self, key: SpoolKey) -> Result<Spool, Error> {
        let inner = self
            .shared
            .blocking("blobs.spool_open", move |shared| {
                ensure_private_dir(&shared.layout.logs_dir())?;
                let path = shared.layout.spool_path(key);
                let length = crate::fsops::regular_file_len(&path)?.unwrap_or_default();
                let mut options = OpenOptions::new();
                options.create(true).append(true);
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
                let file = options.open(path).map_err(io_error)?;
                shared.spool_accounting(
                    key,
                    file,
                    length,
                    length >= shared.limits.max_spool_bytes(),
                )
            })
            .await?;
        Ok(Spool {
            shared: Arc::clone(&self.shared),
            key,
            inner,
        })
    }

    /// Lists spools present on disk, for crash recovery.
    ///
    /// # Errors
    /// [`ErrorKind::Io`] on directory read failure.
    pub async fn spool_keys(&self) -> Result<Vec<SpoolKey>, Error> {
        self.shared
            .blocking("blobs.spool_keys", |shared| {
                if !real_dir(&shared.layout.logs_dir())? {
                    return Ok(Vec::new());
                }
                let entries = match fs::read_dir(shared.layout.logs_dir()) {
                    Ok(entries) => entries,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        return Ok(Vec::new());
                    }
                    Err(error) => return Err(io_error(error)),
                };
                let mut keys = Vec::new();
                for entry in entries {
                    let entry = entry.map_err(io_error)?;
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
                        continue;
                    }
                    let Some(stem) = name.strip_suffix(".out") else {
                        continue;
                    };
                    if let Ok(id) = stem.parse::<ToolCallId>()
                        && id.to_string() == stem
                    {
                        keys.push(SpoolKey(id.into_bytes()));
                    }
                }
                Ok(keys)
            })
            .await
    }
}

const fn _assert_send_sync<T: Send + Sync>() {}
const _: () = _assert_send_sync::<Spool>();
