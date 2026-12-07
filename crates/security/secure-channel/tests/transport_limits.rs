//! Cross-crate limit agreement between the raw transport and the channel.

#[test]
fn transport_max_message_size_equals_secure_channel_max_data_frame_size() {
    assert_eq!(
        transport_base::MAX_MESSAGE_SIZE,
        hn_code_secure_channel::MAX_DATA_FRAME_SIZE
    );
}
