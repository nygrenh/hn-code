use crate::prelude::*;

use std::{fmt, sync::Arc, time::Duration};

use base::BoxFuture;
use blobs::{BeginUpload, BlobInfo, UploadStage, UploadStatus};
use id_base::{DeviceId, UploadId};
use time_base::Timestamp;

use crate::shared::Shared;

pub(crate) use ops::complete_targets;

mod meta;
mod ops;

/// Upload staging under `uploads/<upload_id>/{meta,data}` of one session.
///
/// `meta` is a small fixed-layout record replaced by write-and-rename; `data`
/// grows only at the received offset. Created from
/// [`FileBlobStore::upload_stage`](crate::FileBlobStore::upload_stage).
/// Operations on one upload are serialized; a concurrent call on the same
/// upload fails with [`ErrorKind::Busy`].
#[derive(Clone)]
pub struct FileUploadStage {
    shared: Arc<Shared>,
}

impl FileUploadStage {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self { shared }
    }
}

impl fmt::Debug for FileUploadStage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FileUploadStage")
            .field("root", &self.shared.layout.root())
            .finish()
    }
}

impl UploadStage for FileUploadStage {
    type Error = Error;

    /// See [`UploadStage::begin`]. Errors: [`ErrorKind::InvalidRequest`] (zero
    /// size), [`ErrorKind::TooLarge`], [`ErrorKind::Busy`],
    /// [`ErrorKind::QuotaExceeded`], [`ErrorKind::Conflict`].
    fn begin<'a>(&'a self, request: BeginUpload) -> BoxFuture<'a, Result<UploadStatus, Error>> {
        Box::pin(async move {
            self.shared
                .blocking("blobs.upload_begin", move |shared| {
                    ops::begin(shared, request)
                })
                .await
        })
    }

    /// See [`UploadStage::chunk`]. A wrong offset is
    /// [`ErrorKind::OffsetMismatch`] carrying the received length.
    fn chunk<'a>(
        &'a self,
        owner: DeviceId,
        upload_id: UploadId,
        offset: u64,
        data: Vec<u8>,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<UploadStatus, Error>> {
        Box::pin(async move {
            self.shared
                .blocking("blobs.upload_chunk", move |shared| {
                    ops::chunk(shared, owner, upload_id, offset, &data, now)
                })
                .await
        })
    }

    fn status<'a>(
        &'a self,
        owner: DeviceId,
        upload_id: UploadId,
    ) -> BoxFuture<'a, Result<UploadStatus, Error>> {
        Box::pin(async move {
            self.shared
                .blocking("blobs.upload_status", move |shared| {
                    ops::status(shared, owner, upload_id)
                })
                .await
        })
    }

    /// See [`UploadStage::finish`]. [`ErrorKind::Incomplete`] keeps the
    /// staging; [`ErrorKind::DigestMismatch`] and [`ErrorKind::SizeMismatch`]
    /// remove it.
    fn finish<'a>(
        &'a self,
        owner: DeviceId,
        upload_id: UploadId,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<BlobInfo, Error>> {
        Box::pin(async move {
            self.shared
                .blocking("blobs.upload_finish", move |shared| {
                    ops::finish(shared, owner, upload_id, now)
                })
                .await
        })
    }

    fn abort<'a>(
        &'a self,
        owner: DeviceId,
        upload_id: UploadId,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            self.shared
                .blocking("blobs.upload_abort", move |shared| {
                    ops::abort(shared, owner, upload_id)
                })
                .await
        })
    }

    fn list<'a>(&'a self) -> BoxFuture<'a, Result<Vec<UploadStatus>, Error>> {
        Box::pin(async move { self.shared.blocking("blobs.upload_list", ops::list).await })
    }

    fn expire<'a>(
        &'a self,
        now: Timestamp,
        ttl: Duration,
    ) -> BoxFuture<'a, Result<Vec<UploadId>, Error>> {
        Box::pin(async move {
            self.shared
                .blocking("blobs.upload_expire", move |shared| {
                    ops::expire(shared, now, ttl)
                })
                .await
        })
    }
}

const fn _assert_send_sync<T: Send + Sync>() {}
const _: () = _assert_send_sync::<FileUploadStage>();
