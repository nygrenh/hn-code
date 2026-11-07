//! Fixed-layout staging record stored as `uploads/<id>/meta`.
use crate::prelude::*;

use blobs::{BlobDigest, MediaType, UploadState};
use id_base::{DeviceId, IdempotencyKey};
use time_base::Timestamp;

const MAGIC: [u8; 4] = *b"TUP1";
/// magic, owner, key, size, digest, media code, created, last chunk, state.
const LEN: usize = 4 + 32 + 16 + 8 + 32 + 1 + 8 + 8 + 1;

#[derive(Clone, Copy, Debug)]
pub(super) struct Meta {
    pub(super) owner: DeviceId,
    pub(super) key: IdempotencyKey,
    pub(super) size: u64,
    pub(super) digest: BlobDigest,
    pub(super) media_type: MediaType,
    pub(super) created_at: Timestamp,
    pub(super) last_chunk_at: Timestamp,
    pub(super) state: UploadState,
}

impl Meta {
    pub(super) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(LEN);
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(self.owner.as_bytes());
        out.extend_from_slice(self.key.as_bytes());
        out.extend_from_slice(&self.size.to_be_bytes());
        out.extend_from_slice(self.digest.as_bytes());
        out.push(self.media_type.code());
        out.extend_from_slice(&self.created_at.unix_millis().to_be_bytes());
        out.extend_from_slice(&self.last_chunk_at.unix_millis().to_be_bytes());
        out.push(match self.state {
            UploadState::Receiving => 0,
            UploadState::Complete => 1,
        });
        out
    }

    pub(super) fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let corrupt = || blobs_fs_err!(Corrupt, "upload record is malformed");
        if bytes.len() != LEN {
            return Err(corrupt());
        }
        let mut reader = Reader { bytes, position: 0 };
        if reader.array::<4>()? != MAGIC {
            return Err(corrupt());
        }
        let owner = DeviceId::from_bytes(reader.array()?);
        let key = IdempotencyKey::from_bytes(reader.array()?);
        let size = u64::from_be_bytes(reader.array()?);
        let digest = BlobDigest::from_bytes(reader.array()?);
        let media_type = MediaType::from_code(reader.array::<1>()?[0])
            .map_err(|error| blobs_fs_err!(Corrupt, "upload record is malformed", error,))?;
        let created_at = timestamp(i64::from_be_bytes(reader.array()?))?;
        let last_chunk_at = timestamp(i64::from_be_bytes(reader.array()?))?;
        let state = match reader.array::<1>()?[0] {
            0 => UploadState::Receiving,
            1 => UploadState::Complete,
            _ => return Err(corrupt()),
        };
        Ok(Self {
            owner,
            key,
            size,
            digest,
            media_type,
            created_at,
            last_chunk_at,
            state,
        })
    }
}

fn timestamp(millis: i64) -> Result<Timestamp, Error> {
    Timestamp::from_unix_millis(millis)
        .map_err(|error| blobs_fs_err!(Corrupt, "upload record is malformed", error,))
}

struct Reader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl Reader<'_> {
    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let end = self.position + N;
        let slice = self
            .bytes
            .get(self.position..end)
            .and_then(|slice| <[u8; N]>::try_from(slice).ok())
            .ok_or_else(|| blobs_fs_err!(Corrupt, "upload record is malformed"))?;
        self.position = end;
        Ok(slice)
    }
}
