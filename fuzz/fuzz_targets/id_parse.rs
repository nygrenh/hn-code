#![no_main]

use id_base::Id;
use libfuzzer_sys::fuzz_target;

// `Id::parse` wraps `Uuid::parse_str` over arbitrary text. Must never panic.
fuzz_target!(|data: &str| {
    let _ = Id::parse(data);
});
