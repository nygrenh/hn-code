//! Key fingerprints: `SHA-256(tag ‖ noise_static_pub)` under a per-role tag.
use crate::prelude::*;

use std::{fmt, str::FromStr};

use integrity_base::{DomainTag, Sha256Hasher};

/// Byte length of a Noise static public key (X25519).
pub const STATIC_PUB_LEN: usize = 32;

macro_rules! fingerprint_id {
    ($(#[$meta:meta])* $name:ident, $tag:expr) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name([u8; 32]);

        impl $name {
            /// Derives the fingerprint of a Noise static public key.
            pub fn from_static_pub(static_pub: &[u8; STATIC_PUB_LEN]) -> Self {
                let mut hasher = Sha256Hasher::tagged($tag);
                hasher.update(static_pub);
                Self(hasher.finalize().into_bytes())
            }

            /// Wraps stored or received fingerprint bytes at an explicit boundary.
            pub const fn from_bytes(bytes: [u8; 32]) -> Self {
                Self(bytes)
            }

            /// Borrows the fingerprint bytes.
            pub const fn as_bytes(&self) -> &[u8; 32] {
                &self.0
            }

            /// Returns the fingerprint bytes.
            pub const fn into_bytes(self) -> [u8; 32] {
                self.0
            }

            /// Returns the first 8 bytes as 16 hex digits, for display only.
            pub fn to_short_string(&self) -> String {
                serde_base::hex::encode(self.0.get(..8).unwrap_or_default())
            }
        }

        impl From<[u8; 32]> for $name {
            fn from(bytes: [u8; 32]) -> Self {
                Self(bytes)
            }
        }

        impl From<$name> for [u8; 32] {
            fn from(id: $name) -> Self {
                id.0
            }
        }

        impl AsRef<[u8; 32]> for $name {
            fn as_ref(&self) -> &[u8; 32] {
                &self.0
            }
        }

        impl TryFrom<&[u8]> for $name {
            type Error = Error;

            /// Converts a stored byte slice, for example a SQLite `BLOB`.
            fn try_from(bytes: &[u8]) -> Result<Self, Error> {
                crate::uuid_id::array_from_slice(bytes).map(Self)
            }
        }

        impl fmt::Display for $name {
            /// Formats as 64 lowercase hex digits.
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&serde_base::hex::encode(&self.0))
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "{}({self})", stringify!($name))
            }
        }

        impl FromStr for $name {
            type Err = Error;

            /// Parses 64 lowercase hex digits, the only accepted form.
            fn from_str(text: &str) -> Result<Self, Error> {
                parse_hex(text).map(Self)
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: serde::Serializer,
            {
                serde_base::fixed_bytes::serialize(&self.0, serializer)
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                serde_base::fixed_bytes::deserialize(deserializer).map(Self)
            }
        }
    };
}

fingerprint_id!(
    /// A master's identity: `SHA-256("hn-code:master-id:v1" ‖ master_static_pub)`.
    MasterId,
    DomainTag::MASTER_ID_V1
);

fingerprint_id!(
    /// A device's identity under one master:
    /// `SHA-256("hn-code:device-id:v1" ‖ device_static_pub)`.
    DeviceId,
    DomainTag::DEVICE_ID_V1
);

fn parse_hex(text: &str) -> Result<[u8; 32], Error> {
    serde_base::hex::decode_array(text).map_err(|error| {
        id_err!(
            InvalidFormat,
            "fingerprint must be 64 lowercase hex digits",
            error
        )
    })
}
