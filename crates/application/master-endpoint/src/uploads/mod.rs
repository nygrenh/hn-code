//! Staged uploads for `PutBlob*` (S3-2 §3.9, S3-3 §7.3): the port and its store adapter.
use crate::prelude::*;

use std::{
    collections::HashMap,
    fmt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use base::{BoxError, BoxFuture};
use blobs::{BeginUpload, BlobInfo, UploadStage, UploadState, UploadStatus};
use id_base::{DeviceId, SessionId, UploadId};
use time_base::Timestamp;

pub(crate) use registry::Uploads;

mod registry;

/// Session stages kept open; idle ones are dropped first when full.
const MAX_CACHED_STAGES: usize = 64;

/// Why a staged upload refused a request; the adapter classifies its own errors.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UploadFault {
    /// Unknown, foreign or expired upload.
    NotFound,
    /// A chunk not at the received length.
    Offset {
        /// Bytes received so far.
        received: u64,
    },
    /// Finish before every byte arrived.
    Incomplete,
    /// The bytes do not hash to the declared digest or size; the staging is gone.
    DigestMismatch,
    /// Larger than one upload may be.
    TooLarge,
    /// The session's blob quota is used up.
    QuotaExceeded,
    /// Too many staged uploads.
    Busy,
    /// The key was used for other content, or the upload already finished.
    Conflict,
    /// A malformed request, such as an empty chunk.
    Invalid,
}

/// Stages chunked uploads per session. An open, object-safe port.
///
/// Every method is cancel-safe in the sense of [`UploadStage`]: dropping the future stops
/// the wait only. The caller owns deadlines.
pub trait BlobUploads: Send + Sync {
    /// Creates or resumes the upload `request.key` of `request.owner` in `session`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Upload`] with `TooLarge`, `QuotaExceeded`, `Busy` or `Conflict`;
    /// [`ErrorKind::Io`] for storage failures. Nothing is staged on error.
    fn begin(
        &self,
        session: SessionId,
        request: BeginUpload,
    ) -> BoxFuture<'_, Result<UploadStatus, Error>>;

    /// Appends `data` at `offset`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Upload`] with `NotFound`, `Offset{received}`, `Conflict`, `TooLarge`
    /// or `Invalid`; [`ErrorKind::Io`]. Nothing is appended on error.
    fn chunk(
        &self,
        session: SessionId,
        owner: DeviceId,
        upload: UploadId,
        offset: u64,
        data: Vec<u8>,
        now: Timestamp,
    ) -> BoxFuture<'_, Result<UploadStatus, Error>>;

    /// Verifies and publishes the blob; idempotent once complete.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Upload`] with `Incomplete` (resumable), `DigestMismatch` (discarded)
    /// or `NotFound`; [`ErrorKind::Io`].
    fn finish(
        &self,
        session: SessionId,
        owner: DeviceId,
        upload: UploadId,
        now: Timestamp,
    ) -> BoxFuture<'_, Result<BlobInfo, Error>>;

    /// Removes the staging; idempotent.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Upload`] with `NotFound` for another device's upload; [`ErrorKind::Io`].
    fn abort(
        &self,
        session: SessionId,
        owner: DeviceId,
        upload: UploadId,
    ) -> BoxFuture<'_, Result<(), Error>>;

    /// The finished uploads of `owner` in `session`, from the staging itself, so a
    /// restart loses none.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`]. No side effects.
    fn finished(
        &self,
        session: SessionId,
        owner: DeviceId,
    ) -> BoxFuture<'_, Result<Vec<UploadStatus>, Error>>;

    /// Removes staging of `session` idle for longer than `ttl`; returns the removed ids.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`]; removals before the failure stay.
    fn expire(
        &self,
        session: SessionId,
        now: Timestamp,
        ttl: Duration,
    ) -> BoxFuture<'_, Result<Vec<UploadId>, Error>>;
}

/// A [`BlobUploads`] over per-session [`UploadStage`]s under `<data dir>/sessions/<id>`.
///
/// `open` builds a session's stage; `classify` names the [`UploadFault`] of an adapter
/// error, `None` for an operational failure. Stages are cached so that one session's
/// chunks share the adapter's per-upload locks.
pub struct StoreUploads<F, C, U> {
    sessions: PathBuf,
    open: F,
    classify: C,
    stages: Mutex<HashMap<SessionId, Arc<U>>>,
}

impl<F, C, U> fmt::Debug for StoreUploads<F, C, U> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoreUploads")
            .field("sessions", &self.sessions)
            .finish_non_exhaustive()
    }
}

impl<F, C, U> StoreUploads<F, C, U> {
    /// Opens each session's stage with `open` under `data_dir/sessions`.
    pub fn new(data_dir: &Path, open: F, classify: C) -> Self {
        Self {
            sessions: data_dir.join("sessions"),
            open,
            classify,
            stages: Mutex::new(HashMap::new()),
        }
    }
}

impl<F, C, U, E> StoreUploads<F, C, U>
where
    F: Fn(&Path) -> Result<U, E> + Send + Sync,
    E: Into<BoxError>,
    U: UploadStage + 'static,
    C: Fn(&U::Error) -> Option<UploadFault> + Send + Sync,
{
    fn stage(&self, session: SessionId) -> Result<Arc<U>, Error> {
        let mut stages = self.stages.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(stage) = stages.get(&session) {
            return Ok(Arc::clone(stage));
        }
        if stages.len() >= MAX_CACHED_STAGES {
            stages.retain(|_, stage| Arc::strong_count(stage) > 1);
        }
        let stage = (self.open)(&self.sessions.join(session.to_string()))
            .map(Arc::new)
            .map_err(|source| master_endpoint_err!(Io, "upload stage not opened", source.into()))?;
        stages.insert(session, Arc::clone(&stage));
        Ok(stage)
    }

    fn fail(&self, error: U::Error) -> Error {
        match (self.classify)(&error) {
            Some(fault) => master_endpoint_err!(Upload { fault }, "upload refused", error),
            None => master_endpoint_err!(Io, "upload storage failed", error),
        }
    }
}

impl<F, C, U, E> BlobUploads for StoreUploads<F, C, U>
where
    F: Fn(&Path) -> Result<U, E> + Send + Sync,
    E: Into<BoxError>,
    U: UploadStage + 'static,
    C: Fn(&U::Error) -> Option<UploadFault> + Send + Sync,
{
    fn begin(
        &self,
        session: SessionId,
        request: BeginUpload,
    ) -> BoxFuture<'_, Result<UploadStatus, Error>> {
        Box::pin(async move {
            let stage = self.stage(session)?;
            stage.begin(request).await.map_err(|error| self.fail(error))
        })
    }

    fn chunk(
        &self,
        session: SessionId,
        owner: DeviceId,
        upload: UploadId,
        offset: u64,
        data: Vec<u8>,
        now: Timestamp,
    ) -> BoxFuture<'_, Result<UploadStatus, Error>> {
        Box::pin(async move {
            let stage = self.stage(session)?;
            stage
                .chunk(owner, upload, offset, data, now)
                .await
                .map_err(|error| self.fail(error))
        })
    }

    fn finish(
        &self,
        session: SessionId,
        owner: DeviceId,
        upload: UploadId,
        now: Timestamp,
    ) -> BoxFuture<'_, Result<BlobInfo, Error>> {
        Box::pin(async move {
            let stage = self.stage(session)?;
            stage
                .finish(owner, upload, now)
                .await
                .map_err(|error| self.fail(error))
        })
    }

    fn abort(
        &self,
        session: SessionId,
        owner: DeviceId,
        upload: UploadId,
    ) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move {
            let stage = self.stage(session)?;
            stage
                .abort(owner, upload)
                .await
                .map_err(|error| self.fail(error))
        })
    }

    fn finished(
        &self,
        session: SessionId,
        owner: DeviceId,
    ) -> BoxFuture<'_, Result<Vec<UploadStatus>, Error>> {
        Box::pin(async move {
            let stage = self.stage(session)?;
            let listed = stage.list().await.map_err(|error| self.fail(error))?;
            Ok(listed
                .into_iter()
                .filter(|status| status.owner == owner && status.state == UploadState::Complete)
                .collect())
        })
    }

    fn expire(
        &self,
        session: SessionId,
        now: Timestamp,
        ttl: Duration,
    ) -> BoxFuture<'_, Result<Vec<UploadId>, Error>> {
        Box::pin(async move {
            let stage = self.stage(session)?;
            stage
                .expire(now, ttl)
                .await
                .map_err(|error| self.fail(error))
        })
    }
}
