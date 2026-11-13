use crate::prelude::*;

use std::{fmt, str::FromStr};

const MASTER_IDENTITY: &str = "master-identity";
const PROVIDER_PREFIX: &str = "provider-";
const CREDENTIAL_PREFIX: &str = "master-";
const PROFILE_ID_LEN: usize = 16;
const MASTER_ID_LEN: usize = 32;
const CREDENTIAL_VERSION_HEX_LEN: usize = 16;

/// The kind of secret an alias names; each alias namespace holds one kind.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SecretKind {
    /// The master's Noise static keypair (`master-identity`).
    MasterIdentity,
    /// A client's per-master device credential (`master-<master_id hex>`).
    DeviceCredential,
    /// A provider API key (`provider-<profile_id hex>-<version hex>`).
    ProviderKey,
}

impl SecretKind {
    /// File-name suffix used by the file backend.
    pub(crate) const fn file_suffix(self) -> &'static str {
        match self {
            Self::MasterIdentity => "noise",
            Self::DeviceCredential => "credential",
            Self::ProviderKey => "secret",
        }
    }
}

/// A validated key-store alias.
///
/// Only three shapes exist: `master-identity`, `provider-<32 lowercase hex>-<16
/// lowercase hex version>` (profile id and credential version) and
/// `master-<64 lowercase hex>` (master id). The shape fixes
/// the [`SecretKind`], so an alias can never escape the store directory or
/// name a record of another kind.
#[derive(Clone, Eq, Hash, PartialEq)]
pub struct KeyAlias {
    text: String,
    kind: SecretKind,
}

impl KeyAlias {
    /// The master's Noise identity alias.
    #[must_use]
    pub fn master_identity() -> Self {
        Self {
            text: MASTER_IDENTITY.to_owned(),
            kind: SecretKind::MasterIdentity,
        }
    }

    /// The provider-key alias for a 16-byte model-profile id.
    #[must_use]
    pub fn provider(profile_id: &[u8; PROFILE_ID_LEN]) -> Self {
        Self::provider_version(profile_id, 1)
    }

    /// The client device-credential alias for a 32-byte master id.
    #[must_use]
    pub fn master_credential(master_id: &[u8; MASTER_ID_LEN]) -> Self {
        Self {
            text: format!("{CREDENTIAL_PREFIX}{}", hex(master_id)),
            kind: SecretKind::DeviceCredential,
        }
    }

    /// The immutable provider-key alias for a profile credential version.
    #[must_use]
    pub fn provider_version(profile_id: &[u8; PROFILE_ID_LEN], version: u64) -> Self {
        Self {
            text: format!("{PROVIDER_PREFIX}{}-{version:016x}", hex(profile_id)),
            kind: SecretKind::ProviderKey,
        }
    }

    /// Parses an alias, such as a stored `credential_ref`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidAlias`] for any text that is not one of the
    /// three alias shapes, including path separators, dots, uppercase hex and
    /// wrong lengths. No I/O occurs.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let kind = if text == MASTER_IDENTITY {
            SecretKind::MasterIdentity
        } else if text.strip_prefix(PROVIDER_PREFIX).is_some_and(|rest| {
            let (profile, version) = rest.split_once('-').unwrap_or_default();
            is_lower_hex(profile, PROFILE_ID_LEN)
                && version.len() == CREDENTIAL_VERSION_HEX_LEN
                && is_lower_hex(version, CREDENTIAL_VERSION_HEX_LEN / 2)
                && version != "0000000000000000"
        }) {
            SecretKind::ProviderKey
        } else if text
            .strip_prefix(CREDENTIAL_PREFIX)
            .is_some_and(|rest| is_lower_hex(rest, MASTER_ID_LEN))
        {
            SecretKind::DeviceCredential
        } else {
            return Err(key_store_err!(
                InvalidAlias,
                "key-store alias has an unsupported shape"
            ));
        };
        Ok(Self {
            text: text.to_owned(),
            kind,
        })
    }

    /// The alias text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The secret kind this alias names.
    #[must_use]
    pub const fn kind(&self) -> SecretKind {
        self.kind
    }

    pub(crate) fn expect_kind(&self, kind: SecretKind) -> Result<(), Error> {
        if self.kind == kind {
            Ok(())
        } else {
            Err(key_store_err!(
                InvalidAlias,
                "key-store alias names a different secret kind"
            ))
        }
    }
}

impl fmt::Debug for KeyAlias {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("KeyAlias").field(&self.text).finish()
    }
}

impl fmt::Display for KeyAlias {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text)
    }
}

impl AsRef<str> for KeyAlias {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

impl FromStr for KeyAlias {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        Self::parse(text)
    }
}

impl TryFrom<&str> for KeyAlias {
    type Error = Error;

    fn try_from(text: &str) -> Result<Self, Error> {
        Self::parse(text)
    }
}

fn is_lower_hex(text: &str, bytes: usize) -> bool {
    text.len() == bytes * 2
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // Writing to a String cannot fail.
        let _infallible = write!(text, "{byte:02x}");
    }
    text
}
