#![no_main]

use libfuzzer_sys::fuzz_target;

// Exercises the model catalogue parser and the error body classification
// OpenRouter responses go through. Must never panic.
fuzz_target!(|data: &[u8]| {
    agent_openrouter::fuzz_support::parse_catalog_bytes(data);
    agent_openrouter::fuzz_support::parse_error_bytes(data);
});
