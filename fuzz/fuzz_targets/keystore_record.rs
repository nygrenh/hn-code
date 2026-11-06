#![no_main]

use key_store::fuzz_support::parse_record_bytes;
use libfuzzer_sys::fuzz_target;

// Key-store record parsers over arbitrary bytes. Must never panic.
fuzz_target!(|data: &[u8]| {
    parse_record_bytes(data);
});
