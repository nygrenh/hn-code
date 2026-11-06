#![allow(
    unused_imports,
    reason = "convention prelude import; this file needs none"
)]
use crate::prelude::*;
/// An opaque transport payload.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct RawMessage(bytes::Bytes);

impl RawMessage {
    /// Copies an opaque payload into a transport message.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self(bytes::Bytes::copy_from_slice(bytes))
    }

    /// Creates an opaque payload from owned bytes.
    pub fn from_vec(bytes: Vec<u8>) -> Self {
        Self(bytes::Bytes::from(bytes))
    }

    /// Borrows the payload bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Consumes the message and returns owned bytes.
    pub fn into_vec(self) -> Vec<u8> {
        self.0.to_vec()
    }

    /// Returns the payload length.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns whether the payload is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl AsRef<[u8]> for RawMessage {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl From<Vec<u8>> for RawMessage {
    fn from(bytes: Vec<u8>) -> Self {
        Self::from_vec(bytes)
    }
}
