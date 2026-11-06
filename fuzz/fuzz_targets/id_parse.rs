#![no_main]

use std::str::FromStr;

use id_base::{DeviceId, MasterId, SessionId};
use libfuzzer_sys::fuzz_target;

// UUID and fingerprint ids parse arbitrary text. Must never panic.
fuzz_target!(|data: &str| {
    let _ = SessionId::from_str(data);
    let _ = DeviceId::from_str(data);
    let _ = MasterId::from_str(data);
});
