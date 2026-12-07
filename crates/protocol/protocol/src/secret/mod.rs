//! Secret-carrying wire values. `Debug` is always redacted (S3-2 §8.3).
use crate::prelude::*;

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeroize::Zeroizing;

use crate::validate::{BoundReason, bound};

/// Most bytes of a provider API key.
pub const MAX_SECRET: usize = 8_192;
/// Most bytes of an invite URI.
pub const MAX_INVITE_URI: usize = 1_024;

/// A provider API key on its way to the master: put-only.
///
/// Encoded like `WireBytes` (1..8192 bytes). The buffer is zeroized on drop,
/// `Debug` prints `<redacted>`, and there is no `Clone` or `Display`. The
/// master decodes it and never encodes it (no S→C kind carries it).
pub struct WriteOnlySecret(Zeroizing<Vec<u8>>);

impl WriteOnlySecret {
    /// Wraps key bytes.
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// Borrows the key bytes, for handing to the key store.
    pub fn expose(&self) -> &[u8] {
        &self.0
    }

    /// Byte length.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the secret is empty (never valid on the wire).
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl PartialEq for WriteOnlySecret {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_slice() == other.0.as_slice()
    }
}

impl Eq for WriteOnlySecret {}

impl fmt::Debug for WriteOnlySecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("WriteOnlySecret(<redacted>)")
    }
}

impl Serialize for WriteOnlySecret {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serde_base::byte_buf::serialize(&self.0, serializer)
    }
}

impl<'de> Deserialize<'de> for WriteOnlySecret {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        serde_base::byte_buf::deserialize(deserializer).map(Self::new)
    }
}

impl Validate for WriteOnlySecret {
    fn validate(&self) -> Result<(), Error> {
        if self.0.is_empty() {
            return Err(bound("secret", BoundReason::TooShort));
        }
        if self.0.len() > MAX_SECRET {
            return Err(bound("secret", BoundReason::TooLong));
        }
        Ok(())
    }
}

/// A 128-bit single-use pairing code. `Debug` is redacted.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct PairingCode([u8; 16]);

impl PairingCode {
    /// Wraps code bytes.
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    /// Borrows the code bytes.
    pub const fn expose(&self) -> &[u8; 16] {
        &self.0
    }
}

impl From<[u8; 16]> for PairingCode {
    fn from(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }
}

impl fmt::Debug for PairingCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PairingCode(<redacted>)")
    }
}

impl Serialize for PairingCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serde_base::fixed_bytes::serialize(&self.0, serializer)
    }
}

impl<'de> Deserialize<'de> for PairingCode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        serde_base::fixed_bytes::deserialize(deserializer).map(Self)
    }
}

/// A `hn-code://pair?…` URI. It embeds the pairing code, so `Debug` is redacted.
#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct InviteUri(String);

impl InviteUri {
    /// Wraps a pairing URI.
    pub fn new(uri: impl Into<String>) -> Self {
        Self(uri.into())
    }

    /// Borrows the URI.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for InviteUri {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("InviteUri(<redacted>)")
    }
}

impl Validate for InviteUri {
    fn validate(&self) -> Result<(), Error> {
        crate::validate::text("uri", &self.0, 1, MAX_INVITE_URI)
    }
}

no_bounds!(PairingCode);
