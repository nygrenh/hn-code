#![no_main]

use frame_protocol::{self as protocol, TransferKind};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(frame) = protocol::decode(data) {
        let encoded = protocol::encode(&frame).expect("decoded frame can be encoded");
        assert_eq!(protocol::decode(&encoded).expect("encoded frame"), frame);
    }
    for kind in [
        TransferKind::Args,
        TransferKind::State,
        TransferKind::File,
        TransferKind::Result,
    ] {
        if let Ok(message) = protocol::decode_message(kind, data, protocol::MAX_TEXT_BYTES) {
            let encoded = protocol::encode_message(kind, &message, protocol::MAX_TEXT_BYTES)
                .expect("decoded message can be encoded");
            assert_eq!(
                protocol::decode_message(kind, &encoded, protocol::MAX_TEXT_BYTES)
                    .expect("encoded message"),
                message
            );
        }
    }
});
