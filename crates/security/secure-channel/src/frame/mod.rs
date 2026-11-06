use crate::prelude::*;

/// Handshake frame: `TAUH ‖ version ‖ noise message`.
pub(crate) const HANDSHAKE_TAG: &[u8; 4] = b"TAUH";
/// Data frame: `TAUD ‖ sequence (u64 BE) ‖ ciphertext`; the sequence is the Noise nonce.
pub(crate) const DATA_TAG: &[u8; 4] = b"TAUD";
pub(crate) const FRAME_VERSION: u8 = 1;
pub(crate) const SEQUENCE_SIZE: usize = size_of::<u64>();
pub(crate) const NOISE_TAG_SIZE: usize = 16;
pub(crate) const MAX_NOISE_MESSAGE: usize = 65_535;
pub(crate) const HANDSHAKE_HEADER_SIZE: usize = HANDSHAKE_TAG.len() + 1;
pub(crate) const DATA_HEADER_SIZE: usize = DATA_TAG.len() + SEQUENCE_SIZE;
pub(crate) const MIN_DATA_FRAME_SIZE: usize = DATA_HEADER_SIZE + NOISE_TAG_SIZE;

/// Maximum plaintext per data frame (65 511 B); larger input is rejected before encryption.
pub const MAX_PLAINTEXT_SIZE: usize = MAX_NOISE_MESSAGE - NOISE_TAG_SIZE - SEQUENCE_SIZE;
/// Maximum encoded handshake frame, including its header.
pub const MAX_HANDSHAKE_FRAME_SIZE: usize = HANDSHAKE_HEADER_SIZE + MAX_NOISE_MESSAGE;
/// Maximum encoded data frame (65 539 B), including its header.
pub const MAX_DATA_FRAME_SIZE: usize = DATA_HEADER_SIZE + MAX_PLAINTEXT_SIZE + NOISE_TAG_SIZE;

const _: () = assert!(MAX_PLAINTEXT_SIZE == 65_511);
const _: () = assert!(MAX_DATA_FRAME_SIZE == 65_539);

pub(crate) fn encode_handshake(noise_message: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(HANDSHAKE_HEADER_SIZE + noise_message.len());
    frame.extend_from_slice(HANDSHAKE_TAG);
    frame.push(FRAME_VERSION);
    frame.extend_from_slice(noise_message);
    frame
}

pub(crate) fn decode_handshake(frame: &[u8]) -> Result<&[u8], Error> {
    if frame.len() > MAX_HANDSHAKE_FRAME_SIZE {
        return Err(secure_channel_err!(
            InvalidHandshakeFrame,
            "handshake frame exceeds the size limit"
        ));
    }
    frame
        .strip_prefix(HANDSHAKE_TAG.as_slice())
        .and_then(|rest| rest.strip_prefix(&[FRAME_VERSION]))
        .ok_or_else(|| secure_channel_err!(InvalidHandshakeFrame, "invalid handshake frame header"))
}

/// Splits a data frame into its sequence and ciphertext.
pub(crate) fn decode_data(frame: &[u8]) -> Result<(u64, &[u8]), Error> {
    if !(MIN_DATA_FRAME_SIZE..=MAX_DATA_FRAME_SIZE).contains(&frame.len()) {
        return Err(secure_channel_err!(
            InvalidDataFrame,
            "data frame length is out of range"
        ));
    }
    let rest = frame
        .strip_prefix(DATA_TAG.as_slice())
        .ok_or_else(|| secure_channel_err!(InvalidDataFrame, "invalid data frame tag"))?;
    let (sequence, ciphertext) = rest
        .split_first_chunk::<SEQUENCE_SIZE>()
        .ok_or_else(|| secure_channel_err!(InvalidDataFrame, "data frame has no sequence"))?;
    Ok((u64::from_be_bytes(*sequence), ciphertext))
}
