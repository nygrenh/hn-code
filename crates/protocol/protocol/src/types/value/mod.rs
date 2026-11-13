//! Protocol-owned scalar values: bytes, digests, timestamps, actors.
use crate::prelude::*;

use std::fmt;

use id_base::DeviceId;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::validate::text;

/// Most bytes in a [`PageToken`].
pub const MAX_PAGE_TOKEN: usize = 64;

/// A byte string: length + raw bytes (postcard), base64url-no-pad (JSON).
///
/// `Debug` prints the length only.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct WireBytes(Vec<u8>);

impl WireBytes {
    /// Wraps owned bytes.
    pub const fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    /// Borrows the bytes.
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }

    /// Returns the bytes.
    pub fn into_vec(self) -> Vec<u8> {
        self.0
    }

    /// Byte length.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are no bytes.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<Vec<u8>> for WireBytes {
    fn from(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
}

impl From<WireBytes> for Vec<u8> {
    fn from(bytes: WireBytes) -> Self {
        bytes.0
    }
}

impl AsRef<[u8]> for WireBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for WireBytes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "WireBytes(len={})", self.0.len())
    }
}

impl Serialize for WireBytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serde_base::byte_buf::serialize(&self.0, serializer)
    }
}

impl<'de> Deserialize<'de> for WireBytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        serde_base::byte_buf::deserialize(deserializer).map(Self)
    }
}

/// Declares a 32-byte digest: raw bytes (postcard), lowercase hex (JSON).
macro_rules! digest {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name([u8; 32]);

        impl $name {
            /// Wraps digest bytes.
            pub const fn from_bytes(bytes: [u8; 32]) -> Self {
                Self(bytes)
            }

            /// Borrows the digest bytes.
            pub const fn as_bytes(&self) -> &[u8; 32] {
                &self.0
            }

            /// Returns the digest bytes.
            pub const fn into_bytes(self) -> [u8; 32] {
                self.0
            }
        }

        impl From<[u8; 32]> for $name {
            fn from(bytes: [u8; 32]) -> Self {
                Self(bytes)
            }
        }

        impl From<$name> for [u8; 32] {
            fn from(digest: $name) -> Self {
                digest.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&serde_base::hex::encode(&self.0))
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "{}({self})", stringify!($name))
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serde_base::fixed_bytes::serialize(&self.0, serializer)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                serde_base::fixed_bytes::deserialize(deserializer).map(Self)
            }
        }

        no_bounds!($name);
    };
}

digest!(
    /// SHA-256 of a blob; converted to `integrity-base` at the boundary.
    WireDigest
);
digest!(
    /// Hash of an event record (`SHA-256("tau:event:v1\0" ‖ record)`).
    WireEventHash
);
digest!(
    /// A Noise static public key (X25519).
    StaticPub
);

/// Unix time in milliseconds; converted to `time-base::Timestamp` at the boundary.
#[derive(
    Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize,
)]
pub struct UnixMillis(pub i64);

/// An allow-rule number within one session policy.
#[derive(
    Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize,
)]
pub struct WireRuleId(pub u32);

/// Who did something. Derived from the authenticated connection, never
/// accepted from a request body (S3-2 §8.3).
///
/// Variant order is append-only.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum WireActor {
    /// A paired device.
    Device(DeviceId),
    /// The master itself.
    Master,
}

/// An opaque continuation token for paged reads.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct PageToken(WireBytes);

impl PageToken {
    /// Wraps token bytes.
    pub const fn new(bytes: WireBytes) -> Self {
        Self(bytes)
    }

    /// Borrows token bytes.
    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_slice()
    }
}

impl Validate for PageToken {
    fn validate(&self) -> Result<(), Error> {
        if self.0.len() > MAX_PAGE_TOKEN {
            return Err(crate::validate::bound(
                "page_token",
                crate::BoundReason::TooLong,
            ));
        }
        Ok(())
    }
}

no_bounds!(UnixMillis, WireRuleId, WireActor, WireBytes);

/// Checks a short text field used in several places.
pub(crate) fn name(field: &'static str, value: &str) -> Result<(), Error> {
    text(field, value, 1, crate::MAX_NAME)
}
