#![no_main]

use libfuzzer_sys::fuzz_target;

// Exercises the non-streaming response decode (`serde_json::from_slice::<ResponseBody>`)
// that `OpenAiProvider::attempt_once` runs on the raw HTTP response body. Must never panic.
fuzz_target!(|data: &[u8]| {
    agent_openai::fuzz_support::parse_response_bytes(data);
});
