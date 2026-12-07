//! Exact stored record bytes with their decoded header and hash.
use crate::prelude::*;

use std::fmt;

use crate::{MAX_EVENT_BYTES, record::RecordWire};

/// The exact bytes of one stored event record, its decoded header and hash.
///
/// The bytes are what is stored, hashed and shipped (D9.4); they are never
/// re-encoded. `hash` is always [`EventHash::of_record`] of the bytes.
#[derive(Clone, Eq, PartialEq)]
pub struct EncodedRecord {
    bytes: Vec<u8>,
    record: EventRecord,
    hash: EventHash,
}

impl EncodedRecord {
    /// Encodes `record` and checks the size bound.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::TooLarge`] (`event_too_large`) when the encoding
    /// exceeds [`MAX_EVENT_BYTES`] and [`ErrorKind::Encode`] when encoding fails.
    pub fn encode(record: EventRecord) -> Result<Self, Error> {
        let bytes = serde_base::encode(&record.to_wire())
            .map_err(|error| records_err!(Encode, "failed to encode event record", error))?;
        check_size(bytes.len())?;
        let hash = EventHash::of_record(&bytes);
        Ok(Self {
            bytes,
            record,
            hash,
        })
    }

    /// Decodes stored or received bytes and rejects non-canonical headers (E11).
    ///
    /// The body stays opaque; [`EventRecord::decode_body`] decodes it strictly.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`EncodedRecord::decode`] and
    /// [`ErrorKind::NonCanonical`] when the header is not in canonical form
    /// (for example a non-minimal varint).
    pub fn decode_strict(bytes: Vec<u8>) -> Result<Self, Error> {
        check_size(bytes.len())?;
        let wire = serde_base::decode_strict::<RecordWire>(&bytes).map_err(map_decode_error)?;
        Self::from_parts(bytes, wire)
    }

    /// Decodes stored or received bytes without the canonical-form check.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::TooLarge`] for oversized input,
    /// [`ErrorKind::Decode`] or [`ErrorKind::TrailingBytes`] for malformed
    /// bytes, [`ErrorKind::UnsupportedFormat`] for a format other than
    /// [`EVENT_FORMAT`](crate::EVENT_FORMAT), [`ErrorKind::InvalidHeader`] for a
    /// header rule violation and [`ErrorKind::CriticalFlagMismatch`] for a known
    /// kind with the wrong CRITICAL bit.
    pub fn decode(bytes: Vec<u8>) -> Result<Self, Error> {
        check_size(bytes.len())?;
        let wire = serde_base::decode::<RecordWire>(&bytes).map_err(map_decode_error)?;
        Self::from_parts(bytes, wire)
    }

    /// The exact record bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Returns the exact record bytes.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// The decoded record.
    pub const fn record(&self) -> &EventRecord {
        &self.record
    }

    /// `SHA-256(hn-code:event:v1\0 ‖ bytes)`.
    pub const fn hash(&self) -> EventHash {
        self.hash
    }

    fn from_parts(bytes: Vec<u8>, wire: RecordWire) -> Result<Self, Error> {
        let record = EventRecord::from_wire(wire)?;
        let hash = EventHash::of_record(&bytes);
        Ok(Self {
            bytes,
            record,
            hash,
        })
    }
}

impl fmt::Debug for EncodedRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EncodedRecord")
            .field("len", &self.bytes.len())
            .field("hash", &self.hash)
            .field("seq", &self.record.seq())
            .field("kind", &self.record.kind())
            .finish_non_exhaustive()
    }
}

fn check_size(size: usize) -> Result<(), Error> {
    if size > MAX_EVENT_BYTES {
        return Err(records_err!(
            TooLarge {
                size,
                max: MAX_EVENT_BYTES
            },
            "event record exceeds the maximum event size"
        ));
    }
    if size == 0 {
        return Err(records_err!(Decode, "event record is empty"));
    }
    Ok(())
}

/// Maps a serde-base decode failure to this crate's kinds, keeping the source.
pub(crate) fn map_decode_error(error: serde_base::Error) -> Error {
    match error.kind() {
        serde_base::ErrorKind::TrailingBytes { .. } => {
            records_err!(TrailingBytes, "event bytes have trailing data", error)
        }
        serde_base::ErrorKind::NonCanonical => {
            records_err!(NonCanonical, "event bytes are not canonical", error)
        }
        _ => records_err!(Decode, "failed to decode event bytes", error),
    }
}
