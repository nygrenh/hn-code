#![no_main]

use libfuzzer_sys::fuzz_target;

// Exercises the error-body classification `OpenAiProvider` runs on a failed
// HTTP response. Must never panic.
fuzz_target!(|data: &[u8]| {
    agent_openai::fuzz_support::parse_response_bytes(data);
    agent_openai::fuzz_support::parse_local_models_bytes(data);
});
