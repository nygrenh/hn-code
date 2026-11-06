#![no_main]

use event_records::EncodedRecord;
use libfuzzer_sys::fuzz_target;

// Strict stored-record decode, then the strict body decode. Must never panic.
fuzz_target!(|data: &[u8]| {
    if let Ok(encoded) = EncodedRecord::decode_strict(data.to_vec()) {
        let _ = encoded.record().decode_body();
    }
});
