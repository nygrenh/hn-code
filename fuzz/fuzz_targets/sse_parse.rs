#![no_main]

use libfuzzer_sys::fuzz_target;

// Exercises the SSE decoder and the event assembler that `OpenAiProvider`'s
// stream runs on network bytes. Must never panic.
fuzz_target!(|data: &[u8]| {
    agent_openai::fuzz_support::parse_sse_bytes(data);
});
