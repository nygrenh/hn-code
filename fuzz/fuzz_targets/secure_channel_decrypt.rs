#![no_main]

use libfuzzer_sys::fuzz_target;
use secure_channel::{ClientConfig, ClientHandshake, ServerConfig, ServerHandshake};

// `SecureChannel::decrypt` only makes sense once a real Noise session is
// established, so this target runs a genuine client/server handshake first
// and then feeds arbitrary bytes to the server side's `decrypt`. Must only
// ever return `Ok` or a semantic `Err`, never panic.
fuzz_target!(|data: &[u8]| {
    let Ok(client_config) = ClientConfig::development() else {
        return;
    };
    let Ok(server_config) = ServerConfig::development() else {
        return;
    };
    let Ok(mut client) = ClientHandshake::new(client_config) else {
        return;
    };
    let Ok(mut server) = ServerHandshake::new(server_config) else {
        return;
    };
    let Ok(first) = client.start() else {
        return;
    };
    let Ok(Some(second)) = server.receive(&first) else {
        return;
    };
    let Ok(Some(third)) = client.receive(&second) else {
        return;
    };
    if server.receive(&third).is_err() {
        return;
    }
    let Ok(mut channel) = server.finish() else {
        return;
    };
    let _ = channel.decrypt(data);
});
