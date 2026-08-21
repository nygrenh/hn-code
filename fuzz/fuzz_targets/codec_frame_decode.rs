#![no_main]

use codec_json::JsonCodec;
use libfuzzer_sys::fuzz_target;

// Exercises the untrusted-frame boundary: `decode_frame` (direct JSON) and
// `decode_delimited_frame` (four-byte length prefix, via `delimited_payload`).
// Both must only ever return `Ok` or a semantic `Err`, never panic.
fuzz_target!(|data: &[u8]| {
    let codec = JsonCodec::default();
    let _ = codec.decode_frame(data);
    let _ = codec.decode_delimited_frame(data);
});
