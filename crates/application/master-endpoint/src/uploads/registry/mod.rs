//! Which staged upload belongs to which session and device, with the master-wide bounds
//! and the idle expiry (S3-3 §7.2-§7.3).
use crate::prelude::*;

use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use blobs::{BeginUpload, BlobDigest, BlobInfo, MediaType, UploadState};
use id_base::{DeviceId, IdempotencyKey, SessionId, UploadId};
use observe_base::tracing::debug;
use session::re_exports::BlobRef;
use time_base::Timestamp;

use super::{BlobUploads, UploadFault};

/// One tracked upload.
#[derive(Clone, Copy, Debug)]
struct Staged {
    session: SessionId,
    owner: DeviceId,
    key: IdempotencyKey,
    digest: BlobDigest,
    media_type: MediaType,
    touched: Instant,
    complete: bool,
}

/// A begun or resumed upload.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Begun {
    pub(crate) upload: UploadId,
    pub(crate) received: u64,
}

/// A finished upload an enqueue or edit may adopt.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Adoptable {
    pub(crate) upload: UploadId,
    pub(crate) blob: BlobRef,
}

/// The staged uploads of every connection; a pull through the port on each access.
pub(crate) struct Uploads {
    port: Arc<dyn BlobUploads>,
    staged: Mutex<HashMap<UploadId, Staged>>,
    max_total: usize,
    max_per_device: usize,
    ttl: Duration,
}

fn wall_now() -> Result<Timestamp, Error> {
    Timestamp::now().map_err(|source| master_endpoint_err!(Internal, "no wall clock", source))
}

fn fault(fault: UploadFault) -> Error {
    master_endpoint_err!(Upload { fault }, "upload refused")
}

impl Uploads {
    pub(crate) fn new(
        port: Arc<dyn BlobUploads>,
        max_total: usize,
        max_per_device: usize,
        ttl: Duration,
    ) -> Self {
        Self {
            port,
            staged: Mutex::new(HashMap::new()),
            max_total,
            max_per_device,
            ttl,
        }
    }

    fn staged(&self) -> MutexGuard<'_, HashMap<UploadId, Staged>> {
        self.staged.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Creates or resumes `key`'s upload; the bounds count only uploads not yet tracked.
    pub(crate) async fn begin(
        &self,
        session: SessionId,
        owner: DeviceId,
        key: IdempotencyKey,
        size: u64,
        digest: BlobDigest,
        media_type: MediaType,
    ) -> Result<Begun, Error> {
        {
            let staged = self.staged();
            let resumed = staged
                .values()
                .any(|entry| entry.owner == owner && entry.key == key);
            let owned = staged.values().filter(|entry| entry.owner == owner).count();
            if !resumed && (staged.len() >= self.max_total || owned >= self.max_per_device) {
                return Err(fault(UploadFault::Busy));
            }
        }
        let upload = UploadId::random()
            .map_err(|source| master_endpoint_err!(Entropy, "no upload id", source))?;
        let now = wall_now()?;
        // Staging left from before a restart is tracked nowhere: expire it on access.
        if let Err(error) = self.port.expire(session, now, self.ttl).await {
            debug!(error = %error, "staged uploads not expired");
        }
        let request = BeginUpload {
            owner,
            key,
            upload_id: upload,
            size,
            digest,
            media_type,
            now,
        };
        let status = self.port.begin(session, request).await?;
        let complete = status.state == UploadState::Complete;
        self.staged().insert(
            status.upload_id,
            Staged {
                session,
                owner,
                key,
                digest,
                media_type,
                touched: Instant::now(),
                complete,
            },
        );
        Ok(Begun {
            upload: status.upload_id,
            received: if complete {
                status.size
            } else {
                status.received
            },
        })
    }

    /// The tracked upload of `owner`; an expired one is aborted and reported missing.
    async fn live(&self, owner: DeviceId, upload: UploadId) -> Result<Staged, Error> {
        let found = self.staged().get(&upload).copied();
        let Some(entry) = found.filter(|entry| entry.owner == owner) else {
            return Err(fault(UploadFault::NotFound));
        };
        if entry.touched.elapsed() > self.ttl {
            self.forget(upload);
            if let Err(error) = self.port.abort(entry.session, owner, upload).await {
                debug!(error = %error, "expired upload not removed");
            }
            return Err(fault(UploadFault::NotFound));
        }
        Ok(entry)
    }

    fn forget(&self, upload: UploadId) {
        self.staged().remove(&upload);
    }

    fn touch(&self, upload: UploadId, complete: bool) {
        if let Some(entry) = self.staged().get_mut(&upload) {
            entry.touched = Instant::now();
            entry.complete |= complete;
        }
    }

    /// Drops the entry when the port no longer knows the upload.
    fn settle<T>(&self, upload: UploadId, result: Result<T, Error>) -> Result<T, Error> {
        if let Err(error) = &result
            && matches!(
                error.kind(),
                ErrorKind::Upload {
                    fault: UploadFault::NotFound | UploadFault::DigestMismatch
                }
            )
        {
            self.forget(upload);
        }
        result
    }

    /// Appends a chunk; returns the bytes received.
    pub(crate) async fn chunk(
        &self,
        owner: DeviceId,
        upload: UploadId,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<u64, Error> {
        let entry = self.live(owner, upload).await?;
        let result = self
            .port
            .chunk(entry.session, owner, upload, offset, data, wall_now()?)
            .await;
        let status = self.settle(upload, result)?;
        self.touch(upload, false);
        Ok(status.received)
    }

    /// Verifies and publishes the blob; returns it with its media type.
    pub(crate) async fn finish(
        &self,
        owner: DeviceId,
        upload: UploadId,
    ) -> Result<(BlobInfo, MediaType), Error> {
        let entry = self.live(owner, upload).await?;
        let result = self
            .port
            .finish(entry.session, owner, upload, wall_now()?)
            .await;
        let info = self.settle(upload, result)?;
        self.touch(upload, true);
        Ok((info, entry.media_type))
    }

    /// Removes the upload; unknown uploads are already gone.
    pub(crate) async fn abort(&self, owner: DeviceId, upload: UploadId) -> Result<(), Error> {
        let found = self.staged().get(&upload).copied();
        let Some(entry) = found.filter(|entry| entry.owner == owner) else {
            return Ok(());
        };
        self.port.abort(entry.session, owner, upload).await?;
        self.forget(upload);
        Ok(())
    }

    /// Whether `owner` finished an upload of `digest` in `session` (readable by it alone).
    pub(crate) fn finished_by(
        &self,
        session: SessionId,
        owner: DeviceId,
        digest: BlobDigest,
    ) -> bool {
        self.staged().values().any(|entry| {
            entry.complete
                && entry.session == session
                && entry.owner == owner
                && entry.digest == digest
                && entry.touched.elapsed() <= self.ttl
        })
    }

    /// The finished, unexpired uploads of `owner` in `session` whose digest is one of
    /// `digests`. Read from the staging, so uploads finished before a restart count.
    pub(crate) async fn adoptable(
        &self,
        session: SessionId,
        owner: DeviceId,
        digests: &[BlobDigest],
    ) -> Result<Vec<Adoptable>, Error> {
        if digests.is_empty() {
            return Ok(Vec::new());
        }
        let now = wall_now()?;
        let ttl_ms = i64::try_from(self.ttl.as_millis()).unwrap_or(i64::MAX);
        let finished = self.port.finished(session, owner).await?;
        let mut adoptable: Vec<Adoptable> = Vec::new();
        for status in finished {
            let fresh = now
                .unix_millis()
                .saturating_sub(status.last_chunk_at.unix_millis())
                <= ttl_ms;
            if !fresh
                || !digests.contains(&status.digest)
                || adoptable
                    .iter()
                    .any(|found| found.blob.digest == status.digest)
            {
                continue;
            }
            let media_type = session::re_exports::MediaType::new(status.media_type.as_str())
                .map_err(|source| {
                    master_endpoint_err!(Internal, "staged media type rejected", source)
                })?;
            adoptable.push(Adoptable {
                upload: status.upload_id,
                blob: BlobRef {
                    digest: status.digest,
                    size: status.size,
                    media_type,
                },
            });
        }
        Ok(adoptable)
    }

    /// Removes the staging of adopted uploads; the blobs stay, now referenced.
    pub(crate) async fn adopted(&self, session: SessionId, owner: DeviceId, uploads: &[UploadId]) {
        for upload in uploads {
            self.forget(*upload);
            if let Err(error) = self.port.abort(session, owner, *upload).await {
                debug!(error = %error, "adopted upload staging not removed");
            }
        }
    }

    /// Expires idle uploads: forgets them and lets each session's stage remove its own.
    pub(crate) async fn sweep(&self) {
        let sessions: BTreeSet<SessionId> = {
            let mut staged = self.staged();
            let expired: BTreeSet<SessionId> = staged
                .values()
                .filter(|entry| entry.touched.elapsed() > self.ttl)
                .map(|entry| entry.session)
                .collect();
            staged.retain(|_, entry| entry.touched.elapsed() <= self.ttl);
            expired
        };
        let Ok(now) = wall_now() else {
            return;
        };
        for session in sessions {
            match self.port.expire(session, now, self.ttl).await {
                Ok(removed) => debug!(count = removed.len(), "expired staged uploads"),
                Err(error) => debug!(error = %error, "staged uploads not expired"),
            }
        }
    }
}
