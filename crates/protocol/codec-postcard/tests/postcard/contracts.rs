//! Compile-time cross-task contracts.
use hn_code_codec_postcard::{MAX_BLOB_CHUNK, PostcardCodec};
use hn_code_protocol::*;

use crate::common::{C2S, encode, ping};

const fn assert_send_sync<T: Send + Sync + ?Sized>() {}

const _: () = {
    assert_send_sync::<PostcardCodec>();
    assert_send_sync::<hn_code_codec_postcard::Error>();
};

#[test]
fn postcard_codec_works_as_a_shared_codec_object() {
    let codec: Box<dyn Codec> = Box::new(PostcardCodec);
    let frame = codec
        .encode(FrameHeaderParts::default(), &ping(1), MAX_BODY)
        .expect("encode");
    assert_eq!(frame.as_slice(), encode(&ping(1), 0));
    assert!(matches!(
        codec.decode(frame.as_slice(), C2S),
        Ok(Decoded::Known { .. })
    ));
}

#[test]
fn postcard_blob_chunk_limit_is_48_kib() {
    assert_eq!(MAX_BLOB_CHUNK, 49_152);
    assert_eq!(MAX_BLOB_CHUNK, MAX_BLOB_CHUNK_POSTCARD);
}
