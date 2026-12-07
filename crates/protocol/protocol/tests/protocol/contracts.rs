//! Compile-time cross-task contracts.
use hn_code_protocol::*;

use crate::common::PostcardCodec;

const fn assert_send_sync<T: Send + Sync + ?Sized>() {}

const _: () = {
    assert_send_sync::<dyn Codec>();
    assert_send_sync::<Body>();
    assert_send_sync::<Decoded>();
    assert_send_sync::<FrameBytes>();
    assert_send_sync::<Error>();
    assert_send_sync::<WireError>();
};

#[test]
fn codec_is_object_safe() {
    let codec: Box<dyn Codec> = Box::new(PostcardCodec);
    let body = Body::from(ClientBody::from(Ping { nonce: 1 }));
    let frame = codec
        .encode(FrameHeaderParts::default(), &body, MAX_BODY)
        .expect("encode");
    assert_eq!(frame.len(), HEADER_LEN + 1);
}
