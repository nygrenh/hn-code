//! Compile-time auto-trait and object-use contracts.
use hn_code_codec_json::{Error, JsonCodec, ServerBootstrap};
use protocol::Codec;

const fn assert_send_sync<T: Send + Sync>() {}

const _: () = {
    assert_send_sync::<JsonCodec>();
    assert_send_sync::<Error>();
    assert_send_sync::<ServerBootstrap>();
};

#[test]
fn json_codec_is_usable_as_a_shared_trait_object() {
    let codec: std::sync::Arc<dyn Codec> = std::sync::Arc::new(JsonCodec);
    let frame = codec
        .encode(
            protocol::FrameHeaderParts::default(),
            &protocol::Body::from(protocol::ClientBody::from(protocol::Ping { nonce: 1 })),
            protocol::MAX_BODY,
        )
        .expect("ping encodes");
    assert!(!frame.is_empty());
}
