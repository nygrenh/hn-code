//! Loaded texts of blob user messages, which the context carries instead of previews.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{collections::BTreeMap, fmt};

use session::re_exports::BlobDigest;

/// One loaded blob text: a prefix of the blob, or all of it.
#[derive(Clone, Eq, PartialEq)]
struct Loaded {
    text: String,
    complete: bool,
}

/// Texts of blob user messages by digest. A missing digest renders as its preview.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct BlobTexts {
    texts: BTreeMap<BlobDigest, Loaded>,
}

impl fmt::Debug for BlobTexts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BlobTexts")
            .field("blobs", &self.texts.len())
            .field("bytes", &self.bytes())
            .finish()
    }
}

impl BlobTexts {
    /// No loaded texts.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the text of `digest`; `complete` says whether it is the whole blob.
    pub fn insert(&mut self, digest: BlobDigest, text: String, complete: bool) {
        self.texts.insert(digest, Loaded { text, complete });
    }

    /// The text of `digest` and whether it is the whole blob.
    pub fn get(&self, digest: BlobDigest) -> Option<(&str, bool)> {
        self.texts
            .get(&digest)
            .map(|loaded| (loaded.text.as_str(), loaded.complete))
    }

    /// Bytes of every loaded text.
    pub fn bytes(&self) -> usize {
        self.texts.values().map(|loaded| loaded.text.len()).sum()
    }
}

/// The longest valid UTF-8 prefix of `bytes` within `max` bytes, and whether it is all
/// of a blob of `size` bytes.
pub(crate) fn decode_prefix(mut bytes: Vec<u8>, max: usize, size: u64) -> (String, bool) {
    bytes.truncate(max);
    let read = bytes.len();
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => {
            let valid = error.utf8_error().valid_up_to();
            let mut bytes = error.into_bytes();
            bytes.truncate(valid);
            String::from_utf8(bytes).unwrap_or_default()
        }
    };
    let complete = text.len() == read && u64::try_from(read).is_ok_and(|read| read == size);
    (text, complete)
}
