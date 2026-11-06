#![no_main]

use crypto::FingerprintDomain;
use crypto::generate_noise_keypair;
use libfuzzer_sys::fuzz_target;
use secure_channel::{ClientConfig, ClientHandshake, ServerConfig, ServerHandshake};

// `SecureChannel::decrypt` only makes sense once a real Noise session is
// established, so this target runs a genuine client/server handshake first
// and then feeds arbitrary bytes to the server side's `decrypt`. Must only
// ever return `Ok` or a semantic `Err`, never panic.
fuzz_target!(|data: &[u8]| {
    let (Ok(master), Ok(device)) = (generate_noise_keypair(), generate_noise_keypair()) else {
        return;
    };
    let master_id = master.public_key().fingerprint(FingerprintDomain::MasterId);
    let client_config = ClientConfig::new(device, *master.public_key(), master_id);
    let server_config = ServerConfig::new(master);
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
    let Ok(third) = client.receive(&second) else {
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
