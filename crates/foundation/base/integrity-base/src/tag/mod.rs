#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::fmt;

/// A registered domain-separation prefix hashed before the payload.
///
/// Tags are only constructed here, so the registry is closed and
/// [`DomainTag::ALL`] lists every tag in use.
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub struct DomainTag(&'static [u8]);

impl DomainTag {
    /// Every registered tag.
    pub const ALL: [Self; 7] = [
        Self::COMMAND_V1,
        Self::EVENT_V1,
        Self::MASTER_ID_V1,
        Self::DEVICE_ID_V1,
        Self::INVITE_CODE_V1,
        Self::ENVIRONMENT_V1,
        Self::ENVIRONMENT_SOURCE_V1,
    ];
    /// Idempotency digest over a validated domain command.
    pub const COMMAND_V1: Self = Self(b"hn-code:command:v1\0");
    /// `DeviceId = SHA-256(tag ‖ device_static_pub)`; distinct from the master tag.
    pub const DEVICE_ID_V1: Self = Self(b"hn-code:device-id:v1");
    /// Declared input files of a captured project environment.
    pub const ENVIRONMENT_SOURCE_V1: Self = Self(b"hn-code:environment-source:v1\0");
    /// Captured project environment: source, system, dev shell, variables, shell policy.
    pub const ENVIRONMENT_V1: Self = Self(b"hn-code:environment:v1\0");
    /// Stored event record hash, event format 1 (S3-3 §4.1).
    pub const EVENT_V1: Self = Self(b"hn-code:event:v1\0");
    /// Invite `code_hash = SHA-256(tag ‖ salt ‖ code)`.
    pub const INVITE_CODE_V1: Self = Self(b"hn-code:invite:v1");
    /// `MasterId = SHA-256(tag ‖ master_static_pub)`.
    pub const MASTER_ID_V1: Self = Self(b"hn-code:master-id:v1");

    /// Returns the exact prefix bytes.
    pub const fn as_bytes(&self) -> &'static [u8] {
        self.0
    }
}

impl fmt::Debug for DomainTag {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "DomainTag({})", self.0.escape_ascii())
    }
}

impl AsRef<[u8]> for DomainTag {
    fn as_ref(&self) -> &[u8] {
        self.0
    }
}
