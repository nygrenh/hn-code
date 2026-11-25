#![no_main]

use libfuzzer_sys::fuzz_target;

// Exercises SSE framing, chunk assembly and end-of-stream handling that
// `OpenRouterProvider` runs on network bytes. Must never panic.
fuzz_target!(|data: &[u8]| {
    agent_openrouter::fuzz_support::parse_stream_bytes(data);
});
