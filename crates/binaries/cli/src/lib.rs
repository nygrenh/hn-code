#![cfg(feature = "fuzzing")]
#![forbid(unsafe_code)]
//! Fuzz-only library target for `tau-cli`.
//!
//! `tau-cli` is a binary crate (`src/main.rs`); its `pending` module is
//! private and pulls in the whole-crate `Error` type, so it cannot be linked
//! from an external `cargo fuzz` crate directly. This target instead mirrors
//! the wire format and parse steps of `src/pending/mod.rs`
//! (`PendingRecord`, `PendingStore::read_record`, `parse_request_id`,
//! `parse_identity`), reusing the real `id_base::Id::parse`. Keep this
//! module in sync with `pending::mod` if that format changes.

#[doc(hidden)]
pub mod fuzz_support {
    use id_base::{CommandIdentity, Id};
    use serde::Deserialize;

    /// Mirrors `pending::mod::MAX_RECORD_SIZE`.
    pub const MAX_RECORD_SIZE: u64 = 4_096;
    /// Mirrors `pending::mod::FORMAT_VERSION`.
    pub const FORMAT_VERSION: u8 = 1;

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct PendingRecord {
        version: u8,
        request_id: String,
        command_identity: String,
    }

    /// Mirrors `PendingStore::read_record`'s size check, JSON decode, and
    /// the `parse_request_id`/`parse_identity` calls that follow it.
    pub fn parse_pending_record(bytes: &[u8]) {
        if bytes.len() as u64 > MAX_RECORD_SIZE {
            return;
        }
        let Ok(record) = serde_json::from_slice::<PendingRecord>(bytes) else {
            return;
        };
        if record.version != FORMAT_VERSION {
            return;
        }
        let _request_id = Id::parse(&record.request_id);
        let _identity = parse_identity(&record.command_identity);
    }

    /// Mirrors `pending::mod::parse_identity`'s hex decode.
    fn parse_identity(value: &str) -> Option<CommandIdentity> {
        if value.len() != 64 {
            return None;
        }
        let mut bytes = [0_u8; 32];
        for (index, pair) in value.as_bytes().chunks_exact(2).enumerate() {
            let high = pair.first().copied().and_then(hex_digit)?;
            let low = pair.get(1).copied().and_then(hex_digit)?;
            if let Some(byte) = bytes.get_mut(index) {
                *byte = (high << 4) | low;
            }
        }
        Some(CommandIdentity::from_bytes(bytes))
    }

    /// Mirrors `pending::mod::hex_digit`.
    fn hex_digit(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }
}
