#![no_main]

use libfuzzer_sys::fuzz_target;

// Exercises the shared SSE framing every HTTP provider runs on network bytes,
// split once to cover buffering across reads. Must never panic.
fuzz_target!(|input: (u16, &[u8])| {
    let (split, data) = input;
    agent_http_base::fuzz_support::decode_sse_bytes(data, usize::from(split));
});
