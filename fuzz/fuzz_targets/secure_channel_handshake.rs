#![no_main]

use crypto::generate_noise_keypair;
use libfuzzer_sys::fuzz_target;
use secure_channel::{ServerConfig, ServerHandshake};

// Exercises `decode_handshake` (frame header/length parsing) through the real
// `ServerHandshake::receive` entry point, fed arbitrary bytes as the first
// client frame. Must only ever return `Ok` or a semantic `Err`, never panic.
fuzz_target!(|data: &[u8]| {
    let Ok(master) = generate_noise_keypair() else {
        return;
    };
    let config = ServerConfig::new(master);
    let Ok(mut handshake) = ServerHandshake::new(config) else {
        return;
    };
    let _ = handshake.receive(data);
});
