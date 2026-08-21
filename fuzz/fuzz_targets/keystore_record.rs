#![no_main]

use key_store::fuzz_support::{parse_key_pair_record_bytes, parse_trusted_peers_bytes};
use libfuzzer_sys::fuzz_target;

// Exercises the hand-rolled binary record parsers `parse_key_pair_record`
// (identity/credential records) and `parse_trusted_peers` (trusted-peer
// list). Must never panic, only return `Ok` or a semantic `Err`.
fuzz_target!(|data: &[u8]| {
    parse_key_pair_record_bytes(data);
    parse_trusted_peers_bytes(data);
});
