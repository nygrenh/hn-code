//! Representation-level UUID support and semantic Tau identifier types.
//!
//! [`Id`] is the Tau-owned raw UUID representation used at protocol and
//! persistence boundaries. Domain APIs use the distinct newtypes below so a
//! project, session, event, or request identifier cannot be passed to another
//! API accidentally.
#![forbid(unsafe_code)]

use std::{fmt, str::FromStr};
use uuid::{Builder, Uuid};

error_base::define_error!(
    IdError,
    IdErrorKind,
    id_err {
        InvalidLength { expected: usize, actual: usize },
        InvalidFormat,
        Entropy
    }
);

/// The raw UUID representation used at protocol and persistence boundaries.
#[derive(
    Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub struct Id(Uuid);

impl Id {
    /// Creates a fresh version-4 identifier using operating-system entropy.
    ///
    /// # Errors
    ///
    /// Returns [`IdErrorKind::Entropy`] with the operating-system entropy
    /// error as its source when secure randomness is unavailable. No
    /// identifier is returned on error.
    ///
    /// # Panics
    ///
    /// This method does not panic when entropy is unavailable.
    pub fn new_v4() -> Result<Self, IdError> {
        Self::new_v4_with(getrandom::fill)
    }

    fn new_v4_with<E>(mut fill: impl FnMut(&mut [u8]) -> Result<(), E>) -> Result<Self, IdError>
    where
        E: std::error::Error + Send + Sync + 'static,
    {
        let mut bytes = [0; 16];
        fill(&mut bytes)
            .map_err(|error| id_err!(Entropy, "failed to generate identifier", error))?;
        Ok(Self(Builder::from_random_bytes(bytes).into_uuid()))
    }

    /// Returns the nil identifier.
    pub const fn nil() -> Self {
        Self(Uuid::nil())
    }

    /// Creates an identifier from its 16-byte representation.
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(Uuid::from_bytes(bytes))
    }

    /// Parses an identifier from its canonical textual representation.
    pub fn parse(value: &str) -> Result<Self, IdError> {
        value
            .parse::<Uuid>()
            .map(Self)
            .map_err(|error| id_err!(InvalidFormat, "identifier text is invalid", error))
    }

    /// Creates an identifier from a 128-bit integer.
    pub const fn from_u128(value: u128) -> Self {
        Self(Uuid::from_u128(value))
    }

    /// Creates an identifier from exactly 16 bytes.
    pub fn from_slice(bytes: &[u8]) -> Result<Self, IdError> {
        let array: [u8; 16] = bytes.try_into().map_err(|_error| {
            id_err!(
                InvalidLength {
                    expected: 16,
                    actual: bytes.len()
                },
                "identifier must contain exactly 16 bytes"
            )
        })?;
        Ok(Self::from_bytes(array))
    }

    /// Returns the raw bytes in network order.
    pub const fn as_bytes(&self) -> &[u8; 16] {
        self.0.as_bytes()
    }

    /// Returns the raw bytes in network order.
    pub const fn into_bytes(self) -> [u8; 16] {
        *self.0.as_bytes()
    }

    /// Returns the identifier as a 128-bit integer.
    pub const fn into_u128(self) -> u128 {
        self.0.as_u128()
    }
}

impl fmt::Debug for Id {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("Id").field(&self.0).finish()
    }
}

impl fmt::Display for Id {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl FromStr for Id {
    type Err = IdError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl From<[u8; 16]> for Id {
    fn from(value: [u8; 16]) -> Self {
        Self::from_bytes(value)
    }
}

impl From<Id> for [u8; 16] {
    fn from(value: Id) -> Self {
        value.into_bytes()
    }
}

/// A project identifier.
#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ProjectId(Id);

/// A session identifier.
#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SessionId(Id);

/// An event identifier.
#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct EventId(Id);

/// A request identifier used to correlate retries and responses.
#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct RequestId(Id);

/// A stable identity for the effect of a command, independent of its retry
/// request identifier.
#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CommandIdentity([u8; 32]);

macro_rules! impl_identifier {
    ($name:ident, $description:literal) => {
        impl $name {
            /// Creates a new version-4 identifier using operating-system entropy.
            ///
            /// # Errors
            ///
            /// Returns [`IdErrorKind::Entropy`] with the operating-system
            /// entropy failure as its source. No identifier is returned on
            /// error.
            ///
            /// # Panics
            ///
            /// This method does not panic when entropy is unavailable.
            pub fn new() -> Result<Self, IdError> {
                Id::new_v4().map(Self)
            }

            /// Wraps a raw UUID at an explicit boundary.
            pub const fn from_uuid(value: Id) -> Self {
                Self(value)
            }

            /// Returns the raw UUID for a protocol or persistence boundary.
            pub const fn into_uuid(self) -> Id {
                self.0
            }

            /// Borrows the raw UUID for a protocol or persistence boundary.
            /// Returns the UUID bytes in network order.
            pub const fn as_bytes(&self) -> &[u8; 16] {
                self.0.as_bytes()
            }
        }

        impl From<Id> for $name {
            fn from(value: Id) -> Self {
                Self::from_uuid(value)
            }
        }

        impl From<$name> for Id {
            fn from(value: $name) -> Self {
                value.into_uuid()
            }
        }

        impl AsRef<Id> for $name {
            fn as_ref(&self) -> &Id {
                &self.0
            }
        }

        impl AsRef<[u8; 16]> for $name {
            fn as_ref(&self) -> &[u8; 16] {
                self.as_bytes()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(formatter)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.debug_tuple($description).field(&self.0).finish()
            }
        }
    };
}

impl_identifier!(ProjectId, "ProjectId");
impl_identifier!(SessionId, "SessionId");
impl_identifier!(EventId, "EventId");
impl_identifier!(RequestId, "RequestId");

impl CommandIdentity {
    /// The all-zero identity, useful only as an explicit sentinel.
    pub const ZERO: Self = Self([0; 32]);

    /// Wraps a raw digest at an explicit protocol or persistence boundary.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Returns the raw digest for a protocol or persistence boundary.
    pub const fn into_bytes(self) -> [u8; 32] {
        self.0
    }

    /// Borrows the raw digest for a protocol or persistence boundary.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl From<[u8; 32]> for CommandIdentity {
    fn from(value: [u8; 32]) -> Self {
        Self::from_bytes(value)
    }
}

impl From<CommandIdentity> for [u8; 32] {
    fn from(value: CommandIdentity) -> Self {
        value.into_bytes()
    }
}

impl AsRef<[u8; 32]> for CommandIdentity {
    fn as_ref(&self) -> &[u8; 32] {
        self.as_bytes()
    }
}

impl fmt::Debug for CommandIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("CommandIdentity")
            .field(&hex_preview(&self.0))
            .finish()
    }
}

impl fmt::Display for CommandIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(formatter, "{byte:02x}")?;
        }
        Ok(())
    }
}

fn hex_preview(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Commonly used Tau identifier types.
pub mod prelude;

/// Explicit compatibility exports for code that needs the raw UUID type.
pub mod re_exports;

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn semantic_identifiers_round_trip_through_raw_uuid() {
        let raw = Id::from_bytes([7; 16]);
        let project = ProjectId::from(raw);
        let session = SessionId::from(raw);
        let event = EventId::from(raw);
        let request = RequestId::from(raw);

        assert_eq!(project.into_uuid(), raw);
        assert_eq!(session.into_uuid(), raw);
        assert_eq!(event.into_uuid(), raw);
        assert_eq!(request.into_uuid(), raw);
        assert_eq!(project.as_bytes(), &[7; 16]);
    }

    #[test]
    fn command_identity_round_trips_through_raw_bytes() {
        let raw = [9; 32];
        let identity = CommandIdentity::from(raw);
        assert_eq!(identity.as_bytes(), &raw);
        assert_eq!(<[u8; 32]>::from(identity), raw);
        assert!(!format!("{identity:?}").is_empty());
    }

    #[test]
    fn identifiers_are_thread_safe() {
        assert_send_sync::<ProjectId>();
        assert_send_sync::<SessionId>();
        assert_send_sync::<EventId>();
        assert_send_sync::<RequestId>();
        assert_send_sync::<CommandIdentity>();
    }

    #[test]
    fn raw_identifier_rejects_wrong_length_without_upstream_error() {
        let error = Id::from_slice(&[1, 2, 3]).unwrap_err();
        assert_eq!(
            error.kind(),
            IdErrorKind::InvalidLength {
                expected: 16,
                actual: 3
            }
        );
        assert_eq!(
            error.to_string(),
            "identifier must contain exactly 16 bytes"
        );
    }

    #[test]
    fn raw_identifier_rejects_invalid_text() {
        let error = "not-an-id".parse::<Id>().unwrap_err();
        assert_eq!(error.kind(), IdErrorKind::InvalidFormat);
        assert!(!error.to_string().is_empty());
    }

    #[test]
    fn raw_identifier_preserves_entropy_failure() {
        let error =
            Id::new_v4_with(|_bytes| Err(std::io::Error::other("deterministic entropy failure")))
                .unwrap_err();
        assert_eq!(error.kind(), IdErrorKind::Entropy);
        assert_eq!(
            std::error::Error::source(&error).map(ToString::to_string),
            Some("deterministic entropy failure".to_owned())
        );
    }
}
