use crate::prelude::*;

use std::{
    collections::{HashMap, HashSet},
    fs,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use blobs::BlobDigest;
use id_base::UploadId;
use runtime_base::BlockingPool;

use crate::{layout::Layout, spool::SpoolKey};

pub(crate) struct SpoolAccounting {
    pub(crate) file: Mutex<fs::File>,
    pub(crate) bytes: AtomicU64,
    pub(crate) truncated: AtomicBool,
    pub(crate) append_lock: Mutex<()>,
}

/// State shared by a store, its upload stage and its spools.
pub(crate) struct Shared {
    pub(crate) layout: Layout,
    pub(crate) limits: FsLimits,
    pool: BlockingPool,
    counter: AtomicU64,
    inflight: Mutex<HashMap<BlobDigest, usize>>,
    active_uploads: Mutex<HashSet<UploadId>>,
    lifecycle_lock: Mutex<()>,
    quota: Mutex<QuotaState>,
    spools: Mutex<HashMap<SpoolKey, Arc<SpoolAccounting>>>,
}

impl Shared {
    pub(crate) fn new(layout: Layout, limits: FsLimits, pool: BlockingPool) -> Self {
        Self {
            layout,
            limits,
            pool,
            counter: AtomicU64::new(0),
            inflight: Mutex::new(HashMap::new()),
            active_uploads: Mutex::new(HashSet::new()),
            lifecycle_lock: Mutex::new(()),
            quota: Mutex::new(QuotaState::default()),
            spools: Mutex::new(HashMap::new()),
        }
    }

    /// Runs `work` on the blocking pool.
    pub(crate) async fn blocking<T, F>(
        self: &Arc<Self>,
        task: &'static str,
        work: F,
    ) -> Result<T, Error>
    where
        F: FnOnce(&Self) -> Result<T, Error> + Send + 'static,
        T: Send + 'static,
    {
        let shared = Arc::clone(self);
        self.pool
            .run(task, move || work(&shared))
            .await
            .map_err(|error| match error.kind() {
                runtime_base::ErrorKind::Busy => {
                    blobs_fs_err!(Busy, "blocking pool is busy", error,)
                }
                _ => blobs_fs_err!(Internal, "blocking work did not complete", error,),
            })?
    }

    /// Returns a process-unique suffix for temporary names.
    pub(crate) fn next_suffix(&self) -> u64 {
        self.counter.fetch_add(1, Ordering::Relaxed)
    }

    pub(crate) fn lock_inflight(
        &self,
    ) -> Result<MutexGuard<'_, HashMap<BlobDigest, usize>>, Error> {
        lock(&self.inflight)
    }

    /// Marks `digest` as being published until the guard drops.
    pub(crate) fn mark_inflight(&self, digest: BlobDigest) -> Result<InflightGuard<'_>, Error> {
        let mut map = self.lock_inflight()?;
        *map.entry(digest).or_insert(0) += 1;
        Ok(InflightGuard {
            shared: self,
            digest,
        })
    }

    /// Takes exclusive use of an upload; `Busy` if another operation holds it.
    pub(crate) fn lock_upload(&self, id: UploadId) -> Result<UploadGuard<'_>, Error> {
        if !lock(&self.active_uploads)?.insert(id) {
            return Err(blobs_fs_err!(Busy, "upload is in use"));
        }
        Ok(UploadGuard { shared: self, id })
    }

    pub(crate) fn is_upload_active(&self, id: UploadId) -> Result<bool, Error> {
        Ok(lock(&self.active_uploads)?.contains(&id))
    }

    /// Serializes upload lifecycle changes with begin, expiry and garbage collection.
    pub(crate) fn lock_lifecycle(&self) -> Result<MutexGuard<'_, ()>, Error> {
        lock(&self.lifecycle_lock)
    }

    pub(crate) fn lock_quota(&self) -> Result<MutexGuard<'_, QuotaState>, Error> {
        lock(&self.quota)
    }

    pub(crate) fn spool_accounting(
        &self,
        key: SpoolKey,
        file: fs::File,
        length: u64,
        truncated: bool,
    ) -> Result<Arc<SpoolAccounting>, Error> {
        let mut spools = lock(&self.spools)?;
        Ok(Arc::clone(spools.entry(key).or_insert_with(|| {
            Arc::new(SpoolAccounting {
                file: Mutex::new(file),
                bytes: AtomicU64::new(length),
                truncated: AtomicBool::new(truncated),
                append_lock: Mutex::new(()),
            })
        })))
    }

    pub(crate) fn remove_spool_accounting(&self, key: SpoolKey) -> Result<(), Error> {
        lock(&self.spools)?.remove(&key);
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct QuotaState {
    pub(crate) reserved: u64,
    pub(crate) uploads: HashMap<UploadId, u64>,
}

fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, Error> {
    mutex
        .lock()
        .map_err(|_poisoned| blobs_fs_err!(Internal, "blob state lock is poisoned"))
}

pub(crate) struct InflightGuard<'a> {
    shared: &'a Shared,
    digest: BlobDigest,
}

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        // A poisoned lock leaves the entry; GC then keeps the blob, which is safe.
        if let Ok(mut map) = self.shared.lock_inflight()
            && let Some(count) = map.get_mut(&self.digest)
        {
            *count = count.saturating_sub(1);
            if *count == 0 {
                map.remove(&self.digest);
            }
        }
    }
}

pub(crate) struct UploadGuard<'a> {
    shared: &'a Shared,
    id: UploadId,
}

impl Drop for UploadGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut set) = lock(&self.shared.active_uploads) {
            set.remove(&self.id);
        }
    }
}
