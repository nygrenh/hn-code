use crate::prelude::*;

use std::fmt;

macro_rules! digest_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name([u8; DIGEST_LEN]);

        impl $name {
            /// Wraps stored or received digest bytes at an explicit boundary.
            pub const fn from_bytes(bytes: [u8; DIGEST_LEN]) -> Self {
                Self(bytes)
            }

            /// Borrows the digest bytes.
            pub const fn as_bytes(&self) -> &[u8; DIGEST_LEN] {
                &self.0
            }

            /// Returns the digest bytes.
            pub const fn into_bytes(self) -> [u8; DIGEST_LEN] {
                self.0
            }
        }

        impl From<[u8; DIGEST_LEN]> for $name {
            fn from(bytes: [u8; DIGEST_LEN]) -> Self {
                Self(bytes)
            }
        }

        impl From<$name> for [u8; DIGEST_LEN] {
            fn from(digest: $name) -> Self {
                digest.0
            }
        }

        impl AsRef<[u8; DIGEST_LEN]> for $name {
            fn as_ref(&self) -> &[u8; DIGEST_LEN] {
                &self.0
            }
        }

        impl TryFrom<&[u8]> for $name {
            type Error = Error;

            /// Converts a stored byte slice, for example a SQLite `BLOB`.
            fn try_from(bytes: &[u8]) -> Result<Self, Error> {
                array_from_slice(bytes).map(Self)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write_hex(formatter, &self.0)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "{}({self})", stringify!($name))
            }
        }
    };
}

digest_type!(
    /// A plain SHA-256 output, wrapped by the crate that owns its meaning.
    Sha256Digest
);

digest_type!(
    /// The content address of a blob: untagged SHA-256 of its bytes.
    BlobDigest
);

digest_type!(
    /// The hash of a stored event record: `SHA-256(hn-code:event:v1\0 ‖ record)`.
    EventHash
);

digest_type!(
    /// Identifies the environment a command runs in: source, system, dev shell, variables
    /// and shell policy, hashed under [`DomainTag::ENVIRONMENT_V1`].
    ///
    /// Commands without one run in the baseline environment of the master.
    EnvironmentIdentity
);

digest_type!(
    /// Identifies the declared input files of a captured environment: paths, executable
    /// bits and bytes, hashed under [`DomainTag::ENVIRONMENT_SOURCE_V1`].
    SourceIdentity
);

/// Parses the lowercase hex that `Display` writes.
macro_rules! from_hex {
    ($($name:ident),+) => {
        $(
            impl std::str::FromStr for $name {
                type Err = Error;

                fn from_str(text: &str) -> Result<Self, Error> {
                    read_hex(text).map(Self)
                }
            }
        )+
    };
}

from_hex!(EnvironmentIdentity, SourceIdentity);

impl BlobDigest {
    /// Starts an incremental blob digest for streamed content.
    pub fn hasher() -> BlobHasher {
        BlobHasher::new()
    }

    /// Hashes complete blob bytes.
    pub fn of(bytes: &[u8]) -> Self {
        let mut hasher = BlobHasher::new();
        hasher.update(bytes);
        hasher.finalize()
    }
}

impl EventHash {
    /// Hashes the exact stored record bytes under [`DomainTag::EVENT_V1`].
    pub fn of_record(record: &[u8]) -> Self {
        let mut hasher = Sha256Hasher::tagged(DomainTag::EVENT_V1);
        hasher.update(record);
        Self(hasher.finalize().into_bytes())
    }
}

/// Writes `bytes` as lowercase hex.
fn write_hex(formatter: &mut fmt::Formatter<'_>, bytes: &[u8]) -> fmt::Result {
    bytes
        .iter()
        .try_for_each(|byte| write!(formatter, "{byte:02x}"))
}

fn read_hex(text: &str) -> Result<[u8; DIGEST_LEN], Error> {
    let invalid = || integrity_err!(InvalidHex, "digest must be 64 lowercase hex digits");
    let digit = |byte: u8| match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        _ => Err(invalid()),
    };
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    if pairs.len() != DIGEST_LEN || !rest.is_empty() {
        return Err(invalid());
    }
    let mut bytes = [0; DIGEST_LEN];
    for (byte, [high, low]) in bytes.iter_mut().zip(pairs) {
        *byte = digit(*high)? << 4 | digit(*low)?;
    }
    Ok(bytes)
}

fn array_from_slice(bytes: &[u8]) -> Result<[u8; DIGEST_LEN], Error> {
    bytes.try_into().map_err(|_error| {
        integrity_err!(
            InvalidLength {
                expected: DIGEST_LEN,
                actual: bytes.len()
            },
            "digest must contain exactly 32 bytes"
        )
    })
}
