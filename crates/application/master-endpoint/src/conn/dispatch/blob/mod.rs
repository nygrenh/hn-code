//! Blob requests: `ReadBlob` and the staged `PutBlob*` upload (S3-2 §3.9).
use crate::prelude::*;

use std::str::FromStr;

use blobs::{BlobDigest, MediaType};
use id_base::{DeviceId, UploadId};
use protocol::{
    BlobChunk, BlobRefW, BlobStored, End, Kind, MAX_UPLOAD, Present, PutBlobAborted, PutBlobAck,
    PutBlobReady, ServerBody, WireBytes, WireCodec, WireDigest, WireError,
};

use super::failed;
use crate::{
    conn::Conn,
    wire::errors::{catalog_error, internal, local, malformed_request, upload_error},
};

/// Largest byte range one reply carries in the connection's codec.
pub(super) fn max_chunk(conn: &Conn) -> usize {
    match conn.wire {
        WireCodec::Postcard => protocol::MAX_BLOB_CHUNK_POSTCARD,
        WireCodec::Json => protocol::MAX_BLOB_CHUNK_JSON,
    }
}

fn owner(conn: &Conn) -> Result<DeviceId, WireError> {
    conn.device().ok_or_else(|| {
        local(
            &protocol::ErrorDetail::PairingRequired,
            "pairing required",
            None,
        )
    })
}

fn refused(error: &Error) -> WireError {
    upload_error(error, MAX_UPLOAD)
}

pub(super) async fn read(conn: &Conn, body: &protocol::ReadBlob) -> Result<ServerBody, WireError> {
    let len = usize::try_from(body.len).unwrap_or(usize::MAX);
    if len == 0 || len > max_chunk(conn) {
        return Err(malformed_request("range"));
    }
    let digest = BlobDigest::from_bytes(body.digest.into_bytes());
    // Session records, or the caller's own finished upload (S3-2 §3.9).
    let own = conn.device().is_some_and(|device| {
        conn.shared
            .uploads
            .finished_by(body.session_id, device, digest)
    });
    let referenced = own
        || conn
            .shared
            .runtime
            .blob_referenced(body.session_id, digest)
            .await
            .map_err(failed(conn, Kind::READ_BLOB))?;
    if !referenced {
        return Err(blob_not_found());
    }
    let range = conn
        .shared
        .blobs
        .read(body.session_id, digest, body.offset, len)
        .await
        .map_err(|error| match error.kind() {
            ErrorKind::Invalid { .. } => malformed_request("range"),
            _ => internal("blob read failed"),
        })?;
    let Some(range) = range else {
        return Err(blob_not_found());
    };
    let total = range.total_size();
    let data = range.into_bytes();
    let end = body.offset.saturating_add(data.len() as u64);
    Ok(ServerBody::BlobChunk(BlobChunk {
        digest: body.digest,
        offset: body.offset,
        total_size: total,
        data: WireBytes::new(data),
        end: if end >= total { End::Eof } else { End::More },
    }))
}

fn blob_not_found() -> WireError {
    local(
        &protocol::ErrorDetail::NotFound {
            entity: protocol::NotFoundEntity::BLOB,
        },
        "blob not found",
        None,
    )
}

/// Begins or resumes an upload; a digest the session already holds needs none.
pub(super) async fn begin(
    conn: &Conn,
    body: &protocol::PutBlobBegin,
) -> Result<ServerBody, WireError> {
    let kind = Kind::PUT_BLOB_BEGIN;
    let owner = owner(conn)?;
    if body.size == 0 || body.size > MAX_UPLOAD {
        return Err(malformed_request("size"));
    }
    let media_type = MediaType::from_str(&body.media_type)
        .map_err(|_rejected| malformed_request("media_type"))?;
    let runtime = &conn.shared.runtime;
    let entry = runtime
        .get_session(body.session_id)
        .await
        .map_err(failed(conn, kind))?;
    entry
        .ensure_accepts_work()
        .map_err(|error| catalog_error(&error, kind))?;
    let digest = BlobDigest::from_bytes(body.digest.into_bytes());
    if runtime
        .blob_referenced(body.session_id, digest)
        .await
        .map_err(failed(conn, kind))?
    {
        let upload = UploadId::random().map_err(|_entropy| internal("no upload id"))?;
        return Ok(ServerBody::PutBlobReady(PutBlobReady {
            upload_id: upload,
            received: body.size,
            already_present: Present::Yes,
        }));
    }
    let begun = conn
        .shared
        .uploads
        .begin(
            body.session_id,
            owner,
            body.idempotency_key,
            body.size,
            digest,
            media_type,
        )
        .await
        .map_err(|error| refused(&error))?;
    Ok(ServerBody::PutBlobReady(PutBlobReady {
        upload_id: begun.upload,
        received: begun.received,
        already_present: Present::No,
    }))
}

pub(super) async fn chunk(
    conn: &Conn,
    body: protocol::PutBlobChunk,
) -> Result<ServerBody, WireError> {
    let owner = owner(conn)?;
    let data = body.data.into_vec();
    if data.is_empty() || data.len() > max_chunk(conn) {
        return Err(malformed_request("data"));
    }
    let received = conn
        .shared
        .uploads
        .chunk(owner, body.upload_id, body.offset, data)
        .await
        .map_err(|error| refused(&error))?;
    Ok(ServerBody::PutBlobAck(PutBlobAck {
        upload_id: body.upload_id,
        received,
    }))
}

pub(super) async fn finish(
    conn: &Conn,
    body: &protocol::PutBlobFinish,
) -> Result<ServerBody, WireError> {
    let owner = owner(conn)?;
    let (info, media_type) = conn
        .shared
        .uploads
        .finish(owner, body.upload_id)
        .await
        .map_err(|error| refused(&error))?;
    Ok(ServerBody::BlobStored(BlobStored {
        blob: BlobRefW {
            digest: WireDigest::from_bytes(info.digest().into_bytes()),
            size: info.size(),
            media_type: media_type.as_str().to_owned(),
        },
    }))
}

pub(super) async fn abort(
    conn: &Conn,
    body: &protocol::PutBlobAbort,
) -> Result<ServerBody, WireError> {
    let owner = owner(conn)?;
    conn.shared
        .uploads
        .abort(owner, body.upload_id)
        .await
        .map_err(|error| refused(&error))?;
    Ok(ServerBody::PutBlobAborted(PutBlobAborted {
        upload_id: body.upload_id,
    }))
}
