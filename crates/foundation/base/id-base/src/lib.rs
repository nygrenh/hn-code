//! Representation-level UUID support and semantic Tau identifier types.
//!
//! [`Id`] is retained for protocol and persistence boundaries where a raw UUID
//! is the wire or row representation. Domain APIs use the distinct newtypes
//! below so a project, session, event, or request identifier cannot be passed
//! to another API accidentally.
#![forbid(unsafe_code)]

use std::fmt;

/// The raw UUID representation used at protocol and persistence boundaries.
pub type Id = uuid::Uuid;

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
            /// Creates a new version-4 identifier.
            pub fn new() -> Self {
                Self(Id::new_v4())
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
            pub const fn as_uuid(&self) -> &Id {
                &self.0
            }

            /// Returns the UUID bytes in network order.
            pub const fn as_bytes(&self) -> &[u8; 16] {
                self.0.as_bytes()
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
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
                self.as_uuid()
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

/// The small upstream surface required by Tau's UUID boundary conversions.
pub use uuid::Uuid;

/// Commonly used Tau identifier types.
pub mod prelude {
    pub use crate::{CommandIdentity, EventId, Id, ProjectId, RequestId, SessionId};
}

/// Explicit compatibility exports for code that needs the raw UUID type.
pub mod re_exports {
    pub use crate::{CommandIdentity, EventId, Id, ProjectId, RequestId, SessionId};
    pub use uuid::Uuid;
}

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
}
