//! Growable codes: `OpenCode` (no payload), `OpenEnum` (payload), `Ext` tails.
use crate::prelude::*;

use serde::{Deserialize, Serialize};

use crate::types::WireBytes;
use crate::validate::{BoundReason, bound, count};

/// Most entries in an `ext` list.
pub const MAX_EXT_ENTRIES: usize = 16;
/// Most body bytes summed over an `ext` list.
pub const MAX_EXT_BYTES: usize = 4_096;

/// A growable code with no registry of its own.
#[derive(
    Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize,
)]
pub struct OpenCode(pub u16);

no_bounds!(OpenCode);

/// A growable code with a payload: `body` is canonical postcard of the tag's
/// frozen struct in both codecs. Unknown tags are kept, not decoded.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenEnum {
    /// Variant tag.
    pub tag: u16,
    /// Canonical postcard payload.
    pub body: WireBytes,
}

impl OpenEnum {
    /// Encodes `payload` under `tag`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Encode`] when postcard cannot encode `payload`.
    pub fn pack<T: Serialize>(tag: u16, payload: &T) -> Result<Self, Error> {
        let body = serde_base::encode(payload)
            .map_err(|error| protocol_err!(Encode, "failed to encode open enum payload", error))?;
        Ok(Self {
            tag,
            body: WireBytes::new(body),
        })
    }

    /// Decodes the payload as `T`, requiring canonical bytes.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidBody`] for malformed, trailing or
    /// non-canonical bytes.
    pub fn unpack<'a, T>(&'a self) -> Result<T, Error>
    where
        T: Deserialize<'a> + Serialize,
    {
        serde_base::decode_strict(self.body.as_slice())
            .map_err(|error| protocol_err!(InvalidBody, "invalid open enum payload", error))
    }
}

impl Validate for OpenEnum {
    fn validate(&self) -> Result<(), Error> {
        if self.body.len() > crate::MAX_BODY {
            return Err(bound("open_enum.body", BoundReason::TooLong));
        }
        Ok(())
    }
}

/// One entry of a growable summary's trailing extension list.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ext {
    /// Extension tag (append-only registry; unknown tags are ignored).
    pub tag: u16,
    /// Canonical postcard payload.
    pub body: WireBytes,
}

no_bounds!(Ext);

/// Checks an `ext` list: at most 16 entries and 4 KiB of bodies.
pub(crate) fn ext_list(items: &[Ext]) -> Result<(), Error> {
    count("ext", items.len(), 0, MAX_EXT_ENTRIES)?;
    let total: usize = items.iter().map(|item| item.body.len()).sum();
    if total > MAX_EXT_BYTES {
        return Err(bound("ext", BoundReason::TooLong));
    }
    Ok(())
}
