#![no_main]

use codec_postcard::PostcardCodec;
use libfuzzer_sys::fuzz_target;
use protocol::{Codec, DecodeContext, Decoded, Direction, FrameHeaderParts};

// Untrusted frame boundary: decode in both directions at several `max_body`
// values; a decoded body must re-encode without panicking.
fuzz_target!(|data: &[u8]| {
    let codec = PostcardCodec;
    for direction in [Direction::ClientToServer, Direction::ServerToClient] {
        for max_body in [64, 4_096, 65_000] {
            let context = DecodeContext {
                direction,
                max_body,
            };
            if let Ok(Decoded::Known { header, body }) = codec.decode(data, context) {
                let parts = FrameHeaderParts {
                    flags: header.flags,
                    corr: header.corr,
                    sub: header.sub,
                };
                let _ = codec.encode(parts, &body, max_body);
            }
        }
    }
});
