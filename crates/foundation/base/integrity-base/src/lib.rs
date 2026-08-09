//! Representation-level hashing support and semantic command identities.
//!
//! Protocol and storage layers may use [`Digest`] as their raw 32-byte
//! representation. Domain APIs use semantic hash types when the
//! interpretation matters.
#![forbid(unsafe_code)]

/// The raw SHA-256-sized byte representation used at boundaries.
pub type Digest = [u8; 32];

/// The canonical hash of an event in an event chain.
///
/// This type only establishes the representation and semantic identity of an
/// event hash. Validation that a hash matches a particular event belongs at
/// the domain boundary, where the event's canonical encoding is available.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct EventHash(Digest);

impl EventHash {
    /// The all-zero hash sentinel used while an event is being assembled.
    pub const ZERO: Self = Self([0; 32]);

    /// Wraps a raw digest at an explicit protocol or persistence boundary.
    pub const fn from_digest(digest: Digest) -> Self {
        Self(digest)
    }

    /// Returns the raw digest for an explicit protocol or persistence
    /// boundary.
    pub const fn into_digest(self) -> Digest {
        self.0
    }

    /// Borrows the raw digest for an explicit protocol or persistence
    /// boundary.
    pub const fn as_bytes(&self) -> &Digest {
        &self.0
    }
}

impl From<Digest> for EventHash {
    fn from(digest: Digest) -> Self {
        Self::from_digest(digest)
    }
}

impl From<EventHash> for Digest {
    fn from(hash: EventHash) -> Self {
        hash.into_digest()
    }
}

impl AsRef<Digest> for EventHash {
    fn as_ref(&self) -> &Digest {
        self.as_bytes()
    }
}

impl AsRef<[u8]> for EventHash {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl std::fmt::Display for EventHash {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for byte in self.0 {
            write!(formatter, "{byte:02x}")?;
        }
        Ok(())
    }
}

/// The small SHA-2 surface supported by Tau's hashing implementations.
pub mod sha2 {
    pub use ::sha2::{Digest, Sha256};
}

/// Commonly used Tau integrity types and hashing traits.
pub mod prelude {
    pub use crate::{Digest, EventHash};
    pub use sha2::{Digest as Sha2Digest, Sha256};
}

/// Explicit compatibility exports for the supported hashing surface.
pub mod re_exports {
    pub use crate::{Digest, EventHash};
    pub use sha2::{Digest as Sha2Digest, Sha256};
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn event_hash_round_trips_at_boundaries() {
        let digest = [7; 32];
        let hash = EventHash::from(digest);

        assert_eq!(hash.as_bytes(), &digest);
        assert_eq!(<EventHash as AsRef<Digest>>::as_ref(&hash), &digest);
        assert_eq!(hash.into_digest(), digest);
        assert!(!format!("{hash:?}").is_empty());
        assert_eq!(hash.to_string(), "07".repeat(32));
    }

    #[test]
    fn event_hash_is_thread_safe() {
        assert_send_sync::<EventHash>();
    }
}
