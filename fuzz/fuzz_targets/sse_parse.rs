#![no_main]

use libfuzzer_sys::fuzz_target;

// Exercises the SSE framing scanner (`find_boundary`/`extract_event`) and the
// per-event JSON parse (`parse_event`) that `OpenAiProvider`'s streaming path
// runs on arbitrary network bytes. Must never panic.
fuzz_target!(|data: &[u8]| {
    agent_openai::fuzz_support::parse_sse_bytes(data);
});
