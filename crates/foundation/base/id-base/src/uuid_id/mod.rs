//! Shared representation for the 16-byte UUID identifiers.
use crate::prelude::*;

use std::fmt;

/// Byte lengths of the five hyphen-separated UUID text groups.
const GROUPS: [usize; 5] = [8, 4, 4, 4, 12];

/// Generates a UUID id newtype with bytes, text and Serde representations.
macro_rules! uuid_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name([u8; 16]);

        impl $name {
            /// Creates a random version-4 id from operating-system entropy.
            ///
            /// # Errors
            ///
            /// Returns [`ErrorKind::Entropy`], with the OS error as its source,
            /// when secure randomness is unavailable.
            pub fn random() -> Result<Self, Error> {
                $crate::uuid_id::random_v4().map(Self)
            }

            /// Wraps stored or received id bytes at an explicit boundary.
            pub const fn from_bytes(bytes: [u8; 16]) -> Self {
                Self(bytes)
            }

            /// Borrows the id bytes in network order.
            pub const fn as_bytes(&self) -> &[u8; 16] {
                &self.0
            }

            /// Returns the id bytes in network order.
            pub const fn into_bytes(self) -> [u8; 16] {
                self.0
            }

            /// Whether the bytes carry the RFC 9562 version-4 and variant bits,
            /// as [`Self::random`] sets them.
            pub const fn is_v4(&self) -> bool {
                $crate::uuid_id::is_v4(&self.0)
            }
        }

        impl From<[u8; 16]> for $name {
            fn from(bytes: [u8; 16]) -> Self {
                Self(bytes)
            }
        }

        impl From<$name> for [u8; 16] {
            fn from(id: $name) -> Self {
                id.0
            }
        }

        impl AsRef<[u8; 16]> for $name {
            fn as_ref(&self) -> &[u8; 16] {
                &self.0
            }
        }

        impl TryFrom<&[u8]> for $name {
            type Error = Error;

            /// Converts a stored byte slice, for example a SQLite `BLOB`.
            fn try_from(bytes: &[u8]) -> Result<Self, Error> {
                $crate::uuid_id::array_from_slice(bytes).map(Self)
            }
        }

        impl ::std::fmt::Display for $name {
            /// Formats as lowercase hyphenated UUID text.
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                $crate::uuid_id::write_uuid(formatter, &self.0)
            }
        }

        impl ::std::fmt::Debug for $name {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                write!(formatter, "{}({self})", stringify!($name))
            }
        }

        impl ::std::str::FromStr for $name {
            type Err = Error;

            /// Parses lowercase hyphenated UUID text, the only accepted form.
            fn from_str(text: &str) -> Result<Self, Error> {
                $crate::uuid_id::parse_uuid(text).map(Self)
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: ::serde::Serializer,
            {
                if serializer.is_human_readable() {
                    serializer.collect_str(self)
                } else {
                    ::serde_base::fixed_bytes::serialize(&self.0, serializer)
                }
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: ::serde::Deserializer<'de>,
            {
                if deserializer.is_human_readable() {
                    ::serde_base::text::deserialize_from_str(deserializer)
                } else {
                    ::serde_base::fixed_bytes::deserialize(deserializer).map(Self)
                }
            }
        }
    };
}

/// Version nibble 4 and variant bits `10`.
pub(crate) const fn is_v4(bytes: &[u8; 16]) -> bool {
    bytes[6] >> 4 == 4 && bytes[8] >> 6 == 0b10
}

pub(crate) fn random_v4() -> Result<[u8; 16], Error> {
    random_v4_with(getrandom::fill)
}

/// Builds a v4 UUID from `fill`; split out so tests can inject entropy failure.
pub(crate) fn random_v4_with<E>(
    fill: impl FnOnce(&mut [u8]) -> Result<(), E>,
) -> Result<[u8; 16], Error>
where
    E: std::error::Error + Send + Sync + 'static,
{
    let mut bytes = [0_u8; 16];
    fill(&mut bytes).map_err(|error| id_err!(Entropy, "failed to generate identifier", error))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(bytes)
}

pub(crate) fn array_from_slice<const N: usize>(bytes: &[u8]) -> Result<[u8; N], Error> {
    bytes.try_into().map_err(|_error| {
        id_err!(
            InvalidLength {
                expected: N,
                actual: bytes.len()
            },
            "identifier has the wrong byte length"
        )
    })
}

pub(crate) fn write_uuid(formatter: &mut fmt::Formatter<'_>, bytes: &[u8; 16]) -> fmt::Result {
    let mut rest = bytes.as_slice();
    for (index, group) in GROUPS.iter().enumerate() {
        if index > 0 {
            formatter.write_str("-")?;
        }
        let (head, tail) = rest.split_at_checked(group / 2).ok_or(fmt::Error)?;
        formatter.write_str(&serde_base::hex::encode(head))?;
        rest = tail;
    }
    Ok(())
}

pub(crate) fn parse_uuid(text: &str) -> Result<[u8; 16], Error> {
    let mut groups = text.split('-');
    let mut digits = String::with_capacity(32);
    for expected in GROUPS {
        match groups.next() {
            Some(group) if group.len() == expected => digits.push_str(group),
            _ => return Err(invalid_uuid()),
        }
    }
    if groups.next().is_some() {
        return Err(invalid_uuid());
    }
    serde_base::hex::decode_array(&digits).map_err(|error| {
        id_err!(
            InvalidFormat,
            "identifier must be lowercase hyphenated uuid text",
            error
        )
    })
}

fn invalid_uuid() -> Error {
    id_err!(
        InvalidFormat,
        "identifier must be lowercase hyphenated uuid text"
    )
}
