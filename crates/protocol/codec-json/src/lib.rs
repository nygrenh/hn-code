//! JSON codec for the versioned Tau wire contract.
//!
//! JSON is the currently defined and supported protocol representation. The
//! typed [`JsonCodec`] path enforces the bounded frame size, protocol version,
//! text-resource limit, and semantic frame validation. Direct Serde remains
//! available through the shared DTOs, but its errors are format diagnostics
//! rather than this codec's stable error categories.

#![forbid(unsafe_code)]

use json_base::serde_json;
use serde::{Serialize, de::DeserializeOwned};

pub const DEFAULT_MAX_FRAME_SIZE: usize = 1024 * 1024;
const DELIMITED_PREFIX_BYTES: usize = 4;

error_base::define_error!(
    Error,
    ErrorKind,
    codec_json_err {
        InvalidMaxFrameSize { requested: usize },
        FrameTooLarge,
        TextResourceTooLarge,
        InvalidJson,
        InvalidFrame,
        UnsupportedVersion,
    }
);

#[derive(Clone, Copy, Debug)]
pub struct JsonCodec {
    max_frame_size: usize,
}

impl Default for JsonCodec {
    fn default() -> Self {
        Self {
            max_frame_size: DEFAULT_MAX_FRAME_SIZE,
        }
    }
}

impl JsonCodec {
    /// Creates a codec with a bounded total frame size.
    ///
    /// The limit includes the four-byte prefix used by the delimited adapter.
    /// Direct JSON frames use the same limit without a prefix.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidMaxFrameSize`] for zero or a value above
    /// [`DEFAULT_MAX_FRAME_SIZE`].
    ///
    /// # Panics
    ///
    /// This constructor does not panic for an invalid size.
    pub fn new(max_frame_size: usize) -> Result<Self, Error> {
        Self::try_new(max_frame_size)
    }

    /// Fallibly creates a codec with a bounded total frame size.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidMaxFrameSize`] when `max_frame_size` is
    /// zero or greater than [`DEFAULT_MAX_FRAME_SIZE`]. The codec is not
    /// created on error.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for an invalid size.
    pub fn try_new(max_frame_size: usize) -> Result<Self, Error> {
        if max_frame_size == 0 || max_frame_size > DEFAULT_MAX_FRAME_SIZE {
            return Err(codec_json_err!(
                InvalidMaxFrameSize {
                    requested: max_frame_size
                },
                "JSON frame size is outside the supported range",
            ));
        }
        Ok(Self { max_frame_size })
    }

    /// Returns the maximum total encoded frame size.
    pub const fn max_frame_size(self) -> usize {
        self.max_frame_size
    }

    /// Encodes a value as bounded JSON bytes.
    ///
    /// This is a trusted format adapter for generic Serde values. It does not
    /// validate protocol semantics; use [`JsonCodec::encode_delimited`] for
    /// the length-delimited transport form and construct validated protocol
    /// frames through the protocol boundary.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidJson`] when Serde cannot encode `value`, or
    /// [`ErrorKind::FrameTooLarge`] when the encoded bytes exceed this codec's
    /// configured limit. The codec has no mutable state and remains usable
    /// after an error.
    ///
    /// # Panics
    ///
    /// This method does not panic for serialization or size-limit failures.
    pub fn encode<T: Serialize>(&self, value: &T) -> Result<Vec<u8>, Error> {
        let bytes = serde_json::to_vec(value).map_err(json_error)?;
        self.check_size(bytes.len())?;
        Ok(bytes)
    }

    /// Encodes one validated protocol frame at the JSON resource boundary.
    ///
    /// Unlike [`JsonCodec::encode`], this method validates protocol semantics
    /// and rejects every oversized text resource before the frame leaves the
    /// owning endpoint. Generic `encode` remains available as a trusted format
    /// adapter for non-protocol values.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::TextResourceTooLarge`] for a string or object key
    /// exceeding [`protocol::MAX_TEXT_RESOURCE_BYTES`],
    /// [`ErrorKind::FrameTooLarge`] when the encoded frame exceeds the
    /// configured limit, [`ErrorKind::InvalidFrame`] when protocol validation
    /// fails, or [`ErrorKind::InvalidJson`] when JSON serialization fails. The
    /// codec has no mutable state and remains usable after an error.
    ///
    /// # Panics
    ///
    /// This method does not panic for oversized resources, invalid frames, or
    /// serialization failures.
    pub fn encode_frame(&self, frame: &protocol::Frame) -> Result<Vec<u8>, Error> {
        let bytes = serde_json::to_vec(frame).map_err(json_error)?;
        self.check_size(bytes.len())?;
        let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(json_error)?;
        validate_text_resources(&value)?;
        frame.validate().map_err(|error| {
            codec_json_err!(InvalidFrame, "JSON frame failed protocol validation", error,)
        })?;
        Ok(bytes)
    }

    /// Decodes bounded JSON bytes into a trusted Serde value.
    ///
    /// This is a trusted format adapter and performs no protocol-version or
    /// semantic validation. Untrusted protocol frames must use
    /// [`JsonCodec::decode_frame`] or [`JsonCodec::decode_delimited_frame`].
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::FrameTooLarge`] when `bytes` exceeds the configured
    /// limit, or [`ErrorKind::InvalidJson`] when Serde cannot decode it. No
    /// value is returned and the codec remains usable after an error.
    ///
    /// # Panics
    ///
    /// This method does not panic for malformed or oversized input.
    pub fn decode<T: DeserializeOwned>(&self, bytes: &[u8]) -> Result<T, Error> {
        self.check_size(bytes.len())?;
        serde_json::from_slice(bytes).map_err(json_error)
    }

    /// Decodes and semantically validates one untrusted JSON protocol frame.
    ///
    /// Unlike [`JsonCodec::decode`], this method checks the protocol version
    /// and calls [`protocol::Frame::validate`]. Direct Serde deserialization is
    /// only a trusted format adapter and is not a substitute for this boundary.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::FrameTooLarge`] for an oversized frame,
    /// [`ErrorKind::TextResourceTooLarge`] for a string value or object key
    /// exceeding [`protocol::MAX_TEXT_RESOURCE_BYTES`],
    /// [`ErrorKind::InvalidJson`] for malformed JSON or a missing/invalid
    /// version field, [`ErrorKind::UnsupportedVersion`] for a different
    /// protocol version, or [`ErrorKind::InvalidFrame`] for a frame that fails
    /// protocol validation. Oversized input is rejected before a protocol
    /// frame is materialized; no domain state is changed, and the codec
    /// remains usable after an error. A supported endpoint may translate this
    /// error into a stable wire resource-limit response without attempting a
    /// partial command.
    ///
    /// # Panics
    ///
    /// This method does not panic for malformed, unsupported, or semantically
    /// invalid input.
    pub fn decode_frame(&self, bytes: &[u8]) -> Result<protocol::Frame, Error> {
        self.check_size(bytes.len())?;
        let value: serde_json::Value = serde_json::from_slice(bytes).map_err(json_error)?;
        validate_text_resources(&value)?;
        let version = value
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .and_then(|version| u16::try_from(version).ok())
            .ok_or_else(|| codec_json_err!(InvalidJson, "JSON frame has no valid version"))?;
        if version != protocol::PROTOCOL_VERSION {
            return Err(codec_json_err!(
                UnsupportedVersion,
                format!("unsupported protocol version {}", version),
            ));
        }
        let frame: protocol::Frame = serde_json::from_value(value).map_err(json_error)?;
        frame.validate().map_err(|error| {
            codec_json_err!(InvalidFrame, "JSON frame failed protocol validation", error,)
        })?;
        Ok(frame)
    }

    /// Encodes one length-delimited JSON frame using a four-byte big-endian
    /// length prefix. The JSON payload itself remains canonical and unpadded.
    ///
    /// This is a trusted format adapter for generic Serde values; it does not
    /// validate protocol semantics. Use a validated [`protocol::Frame`] and
    /// [`JsonCodec::decode_delimited_frame`] for untrusted protocol input.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidJson`] for serialization failures,
    /// [`ErrorKind::FrameTooLarge`] when the payload or prefixed frame exceeds
    /// the configured limit, or when the payload length cannot fit the prefix.
    /// The codec remains usable after an error.
    ///
    /// # Panics
    ///
    /// This method does not panic for serialization or size-limit failures.
    pub fn encode_delimited<T: Serialize>(&self, value: &T) -> Result<Vec<u8>, Error> {
        let payload = self.encode(value)?;
        let total_size = payload
            .len()
            .checked_add(DELIMITED_PREFIX_BYTES)
            .ok_or_else(|| codec_json_err!(FrameTooLarge, "JSON delimited frame is too large"))?;
        self.check_size(total_size)?;
        let length = u32::try_from(payload.len()).map_err(|error| {
            codec_json_err!(FrameTooLarge, "JSON frame exceeds u32 length", error,)
        })?;
        let mut frame = Vec::with_capacity(payload.len() + 4);
        frame.extend_from_slice(&length.to_be_bytes());
        frame.extend_from_slice(&payload);
        Ok(frame)
    }

    /// Decodes one length-delimited JSON value without protocol validation.
    ///
    /// This is a trusted format adapter. Untrusted frames must use
    /// [`JsonCodec::decode_delimited_frame`].
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::FrameTooLarge`] for an oversized frame or
    /// [`ErrorKind::InvalidJson`] for a missing, inconsistent, malformed, or
    /// semantically unvalidated payload. The codec remains usable after an
    /// error.
    ///
    /// # Panics
    ///
    /// This method does not panic for malformed or oversized input.
    pub fn decode_delimited<T: DeserializeOwned>(&self, frame: &[u8]) -> Result<T, Error> {
        let payload = delimited_payload(frame, self.max_frame_size)?;
        self.decode(payload)
    }

    /// Decodes and semantically validates one length-delimited protocol frame.
    ///
    /// This is the untrusted frame boundary; direct Serde deserialization and
    /// [`JsonCodec::decode_delimited`] intentionally do not provide the same
    /// protocol validation guarantee.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::FrameTooLarge`] or [`ErrorKind::InvalidJson`] for
    /// invalid framing, [`ErrorKind::TextResourceTooLarge`] for an oversized
    /// string value or object key, and otherwise the same version and semantic
    /// errors as [`JsonCodec::decode_frame`]. The codec remains usable after
    /// an error.
    ///
    /// # Panics
    ///
    /// This method does not panic for malformed, unsupported, or semantically
    /// invalid input.
    pub fn decode_delimited_frame(&self, frame: &[u8]) -> Result<protocol::Frame, Error> {
        let payload = delimited_payload(frame, self.max_frame_size)?;
        self.decode_frame(payload)
    }

    fn check_size(&self, size: usize) -> Result<(), Error> {
        if size > self.max_frame_size {
            return Err(codec_json_err!(
                FrameTooLarge,
                format!("JSON frame is larger than {} bytes", self.max_frame_size),
            ));
        }
        Ok(())
    }
}

fn validate_text_resources(value: &serde_json::Value) -> Result<(), Error> {
    match value {
        serde_json::Value::String(value) => validate_text_resource(value),
        serde_json::Value::Array(values) => values.iter().try_for_each(validate_text_resources),
        serde_json::Value::Object(values) => {
            for (key, value) in values {
                validate_text_resource(key)?;
                validate_text_resources(value)?;
            }
            Ok(())
        }
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {
            Ok(())
        }
    }
}

fn validate_text_resource(value: &str) -> Result<(), Error> {
    if value.len() > protocol::MAX_TEXT_RESOURCE_BYTES {
        return Err(codec_json_err!(
            TextResourceTooLarge,
            "json text resource exceeds the protocol limit",
        ));
    }
    Ok(())
}

fn delimited_payload(frame: &[u8], max_frame_size: usize) -> Result<&[u8], Error> {
    if frame.len() > max_frame_size {
        return Err(codec_json_err!(
            FrameTooLarge,
            format!("JSON frame is larger than {} bytes", max_frame_size),
        ));
    }
    let prefix = frame
        .get(..4)
        .ok_or_else(|| codec_json_err!(InvalidJson, "JSON frame has no length prefix"))?;
    let mut length_bytes = [0_u8; 4];
    length_bytes.copy_from_slice(prefix);
    let length = u32::from_be_bytes(length_bytes) as usize;
    let payload = frame
        .get(4..)
        .ok_or_else(|| codec_json_err!(InvalidJson, "JSON frame has no payload"))?;
    if payload.len() != length {
        return Err(codec_json_err!(InvalidJson, "JSON frame length is invalid"));
    }
    Ok(payload)
}

fn json_error(error: serde_json::Error) -> Error {
    codec_json_err!(InvalidJson, "JSON encoding failed", error,)
}

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests {
    use super::*;
    use id_base::Id;
    use protocol::{
        ChatResponse, Command, Cursor, Frame, Message, ModelProfileApiKey, PairingResponse,
        ResumeRequest, SyncResponse, WireError, WireErrorCode, WireEvent, WireEventPayload,
        WireTimestamp,
    };

    #[test]
    fn round_trips_versioned_sync_frame() {
        let session_id = Id::new_v4().unwrap();
        let event = WireEvent {
            session_id,
            sequence: 1,
            event_id: Id::new_v4().unwrap(),
            occurred_at: WireTimestamp {
                seconds: 2,
                nanoseconds: 3,
            },
            previous_hash: None,
            hash: [7; 32],
            payload: WireEventPayload::SessionStarted,
        };
        let frame = Frame::new(Message::Resume(ResumeRequest {
            request_id: Id::new_v4().unwrap(),
            session_id,
            cursor: Cursor::beginning(),
        }));
        let codec = JsonCodec::default();
        let encoded = codec.encode(&frame).unwrap();
        assert_eq!(codec.decode_frame(&encoded).unwrap(), frame);
        let delimited = codec.encode_delimited(&frame).unwrap();
        assert_eq!(codec.decode_delimited_frame(&delimited).unwrap(), frame);

        let event_frame = Frame::new(Message::Event(event.clone()));
        assert_eq!(
            codec
                .decode_frame(&codec.encode(&event_frame).unwrap())
                .unwrap(),
            event_frame
        );

        let command = Command::AppendMessage {
            request_id: Id::new_v4().unwrap(),
            session_id,
            content: "hello".into(),
        };
        let command_frame = Frame::new(Message::Command(command));
        assert_eq!(
            codec
                .decode_frame(&codec.encode(&command_frame).unwrap())
                .unwrap(),
            command_frame
        );

        let pairing_frame = Frame::new(Message::Pairing(PairingResponse {
            request_id: session_id,
            device_static_key: vec![1; protocol::NOISE_STATIC_KEY_BYTES],
            master_static_key: vec![3; protocol::NOISE_STATIC_KEY_BYTES],
        }));
        assert_eq!(
            codec
                .decode_frame(&codec.encode(&pairing_frame).unwrap())
                .unwrap(),
            pairing_frame
        );

        let sync_frame = Frame::new(Message::Sync(SyncResponse {
            session_id,
            events: vec![event_frame_event(session_id)],
            cursor: Cursor::beginning(),
            complete: true,
        }));
        assert_eq!(
            codec
                .decode_frame(&codec.encode(&sync_frame).unwrap())
                .unwrap(),
            sync_frame
        );

        let error_frame = Frame::new(Message::Error {
            request_id: Some(session_id),
            error: WireError::new(WireErrorCode::InvalidRequest, "request is invalid"),
        });
        assert_eq!(
            codec
                .decode_frame(&codec.encode(&error_frame).unwrap())
                .unwrap(),
            error_frame
        );

        let response_frame = Frame::new(Message::ChatResponse(ChatResponse {
            request_id: Id::new_v4().unwrap(),
            session_id,
            user_event: event,
            content: "model response".into(),
        }));
        assert_eq!(
            codec
                .decode_frame(&codec.encode(&response_frame).unwrap())
                .unwrap(),
            response_frame
        );
    }

    fn event_frame_event(session_id: Id) -> WireEvent {
        WireEvent {
            session_id,
            sequence: 1,
            event_id: Id::from_u128(1),
            occurred_at: WireTimestamp {
                seconds: 2,
                nanoseconds: 3,
            },
            previous_hash: None,
            hash: [7; 32],
            payload: WireEventPayload::SessionStarted,
        }
    }

    #[test]
    fn rejects_oversized_frames() {
        let codec = JsonCodec::new(2).unwrap();
        let error = codec
            .encode(&Frame::new(Message::Error {
                request_id: None,
                error: WireError::new(WireErrorCode::Internal, "response is too large"),
            }))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::FrameTooLarge);
    }

    #[test]
    fn rejects_unsupported_versions_during_frame_decoding() {
        let codec = JsonCodec::default();
        for (encoded, version) in [
            (
                br#"{"version":1,"message":{"Error":{"request_id":null,"error":{"code":"internal","message":"legacy"}}}}"#.as_slice(),
                "1",
            ),
            (
                br#"{"version":2,"message":{"Error":{"request_id":null,"error":{"code":"internal","message":"legacy"}}}}"#.as_slice(),
                "2",
            ),
            (
                br#"{"version":99,"message":{"Error":{"request_id":null,"error":{"code":"internal","message":"future"}}}}"#.as_slice(),
                "99",
            ),
            (
                br#"{"version":7,"message":{"Error":{"request_id":null,"error":{"code":"internal","message":"superseded"}}}}"#.as_slice(),
                "7",
            ),
        ] {
            let error = codec.decode_frame(encoded).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::UnsupportedVersion);
            assert!(error.message().contains(version));
        }
    }

    #[test]
    fn preserves_unknown_event_payloads() {
        let codec = JsonCodec::default();
        let encoded = br#"{"version":8,"message":{"Event":{"session_id":"00000000-0000-0000-0000-000000000001","sequence":2,"event_id":"00000000-0000-0000-0000-000000000002","occurred_at":{"seconds":2,"nanoseconds":3},"previous_hash":null,"hash":[7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7],"payload":{"type":"FutureEvent","data":{"new_field":true,"count":3}}}}}"#;
        let frame = codec.decode_frame(encoded).unwrap();
        let Message::Event(event) = frame.message else {
            panic!("expected event frame");
        };
        assert_eq!(
            event.payload,
            WireEventPayload::Unknown {
                event_type: "FutureEvent".into(),
                data: r#"{"count":3,"new_field":true}"#.into(),
            }
        );
        let reencoded = codec.encode(&Frame::new(Message::Event(event))).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&reencoded).unwrap(),
            serde_json::from_slice::<serde_json::Value>(encoded).unwrap()
        );
    }

    #[test]
    fn current_frame_has_stable_json_vector() {
        let frame = Frame::new(Message::Error {
            request_id: None,
            error: WireError::new(WireErrorCode::InvalidRequest, "request is invalid"),
        });
        let encoded = JsonCodec::default().encode(&frame).unwrap();
        assert_eq!(
            encoded,
            br#"{"version":8,"message":{"Error":{"request_id":null,"error":{"code":"invalid_request","message":"request is invalid"}}}}"#
        );
    }

    #[test]
    fn openrouter_configuration_command_has_a_stable_json_vector() {
        let api_key = ModelProfileApiKey::try_from("transient-test-key".to_owned())
            .expect("test API key should be valid");
        let frame = Frame::new(Message::Command(Command::AddOpenRouterModelProfile {
            request_id: Id::from_u128(1),
            session_id: Id::from_u128(2),
            profile: "router".into(),
            model: "openai/gpt-4.1".into(),
            api_key,
        }));
        assert_eq!(
            JsonCodec::default().encode(&frame).unwrap(),
            br#"{"version":8,"message":{"Command":{"AddOpenRouterModelProfile":{"request_id":"00000000-0000-0000-0000-000000000001","session_id":"00000000-0000-0000-0000-000000000002","profile":"router","model":"openai/gpt-4.1","api_key":"transient-test-key"}}}}"#
        );
    }

    #[test]
    fn chat_response_has_stable_json_vector() {
        let session_id = Id::from_u128(1);
        let response = Frame::new(Message::ChatResponse(ChatResponse {
            request_id: Id::from_u128(2),
            session_id,
            user_event: WireEvent {
                session_id,
                sequence: 1,
                event_id: Id::from_u128(3),
                occurred_at: WireTimestamp {
                    seconds: 2,
                    nanoseconds: 3,
                },
                previous_hash: None,
                hash: [7; 32],
                payload: WireEventPayload::SessionStarted,
            },
            content: "model response".into(),
        }));
        assert_eq!(
            JsonCodec::default().encode(&response).unwrap(),
            br#"{"version":8,"message":{"ChatResponse":{"request_id":"00000000-0000-0000-0000-000000000002","session_id":"00000000-0000-0000-0000-000000000001","user_event":{"session_id":"00000000-0000-0000-0000-000000000001","sequence":1,"event_id":"00000000-0000-0000-0000-000000000003","occurred_at":{"seconds":2,"nanoseconds":3},"previous_hash":null,"hash":[7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7],"payload":{"type":"SessionStarted"}},"content":"model response"}}}"#
        );
    }

    #[test]
    fn exact_limit_is_accepted_and_one_byte_over_is_rejected() {
        let frame = Frame::new(Message::Error {
            request_id: None,
            error: WireError::new(WireErrorCode::Internal, "bounded"),
        });
        let encoded = JsonCodec::default().encode(&frame).unwrap();
        assert_eq!(
            JsonCodec::new(encoded.len())
                .unwrap()
                .decode_frame(&encoded)
                .unwrap(),
            frame
        );
        assert_eq!(
            JsonCodec::new(encoded.len() - 1)
                .unwrap()
                .decode_frame(&encoded)
                .unwrap_err()
                .kind(),
            ErrorKind::FrameTooLarge
        );
    }

    #[test]
    fn rejects_truncated_and_trailing_delimited_frames_without_panicking() {
        let frame = Frame::new(Message::Error {
            request_id: None,
            error: WireError::new(WireErrorCode::Internal, "bounded"),
        });
        let codec = JsonCodec::default();
        let encoded = codec.encode_delimited(&frame).unwrap();

        let malformed = [
            encoded.get(..3).expect("encoded frame has a length prefix"),
            encoded
                .get(..encoded.len() - 1)
                .expect("encoded frame is non-empty"),
        ];
        for malformed in malformed {
            std::panic::catch_unwind(|| codec.decode_delimited_frame(malformed))
                .unwrap()
                .unwrap_err();
        }
        let mut trailing = encoded;
        trailing.push(b' ');
        assert_eq!(
            codec.decode_delimited_frame(&trailing).unwrap_err().kind(),
            ErrorKind::InvalidJson
        );
    }

    #[test]
    fn untrusted_decode_frame_rejects_semantically_invalid_direct_serde_frame() {
        let invalid_timestamp = br#"{"version":8,"message":{"Event":{"session_id":"00000000-0000-0000-0000-000000000001","sequence":1,"event_id":"00000000-0000-0000-0000-000000000002","occurred_at":{"seconds":0,"nanoseconds":1000000000},"previous_hash":null,"hash":[0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0],"payload":{"type":"SessionStarted"}}}}"#;
        // Direct Serde is intentionally only a trusted format adapter: it
        // accepts the DTO, while the typed untrusted boundary must validate it.
        let serde_error = serde_json::from_slice::<Frame>(invalid_timestamp).unwrap();
        assert_eq!(serde_error.version, protocol::PROTOCOL_VERSION);

        let codec_error = JsonCodec::default()
            .decode_frame(invalid_timestamp)
            .unwrap_err();
        assert_eq!(codec_error.kind(), ErrorKind::InvalidFrame);
        assert!(!codec_error.message().contains("ErrorKind"));
    }

    #[test]
    fn custom_limits_are_validated_and_delimited_frames_include_prefix() {
        assert_eq!(
            JsonCodec::new(0).unwrap_err().kind(),
            ErrorKind::InvalidMaxFrameSize { requested: 0 }
        );
        assert!(matches!(
            JsonCodec::try_new(DEFAULT_MAX_FRAME_SIZE + 1)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidMaxFrameSize { .. }
        ));

        let frame = Frame::new(Message::Error {
            request_id: None,
            error: WireError::new(WireErrorCode::Internal, "bounded"),
        });
        let payload = JsonCodec::default().encode(&frame).unwrap();
        let codec = JsonCodec::new(payload.len() + 4).unwrap();
        let encoded = codec.encode_delimited(&frame).unwrap();
        assert_eq!(encoded.len(), payload.len() + 4);
        assert_eq!(codec.decode_delimited_frame(&encoded).unwrap(), frame);

        let too_small = JsonCodec::new(payload.len() + 3).unwrap();
        assert_eq!(
            too_small.encode_delimited(&frame).unwrap_err().kind(),
            ErrorKind::FrameTooLarge
        );
        assert_eq!(
            too_small
                .decode_delimited_frame(&encoded)
                .unwrap_err()
                .kind(),
            ErrorKind::FrameTooLarge
        );
    }

    #[test]
    fn rejects_oversized_command_text_before_materializing_a_frame() {
        let frame = Frame::new(Message::Command(Command::AppendMessage {
            request_id: Id::new_v4().unwrap(),
            session_id: Id::new_v4().unwrap(),
            content: "x".repeat(protocol::MAX_TEXT_RESOURCE_BYTES + 1),
        }));
        let encoded = serde_json::to_vec(&frame).unwrap();
        assert!(encoded.len() < DEFAULT_MAX_FRAME_SIZE);

        let trusted = serde_json::from_slice::<Frame>(&encoded).unwrap();
        let Message::Command(Command::AppendMessage { content, .. }) = trusted.message else {
            panic!("expected append-message command");
        };
        assert_eq!(content.len(), protocol::MAX_TEXT_RESOURCE_BYTES + 1);

        let codec = JsonCodec::default();
        let error = codec.decode_frame(&encoded).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::TextResourceTooLarge);
        let delimited = codec.encode_delimited(&frame).unwrap();
        assert_eq!(
            codec.decode_delimited_frame(&delimited).unwrap_err().kind(),
            ErrorKind::TextResourceTooLarge
        );

        let valid = Frame::new(Message::Error {
            request_id: None,
            error: WireError::new(WireErrorCode::InvalidRequest, "request is invalid"),
        });
        assert_eq!(
            codec.decode_frame(&codec.encode(&valid).unwrap()).unwrap(),
            valid
        );
    }

    #[test]
    fn outbound_frame_encoding_rejects_oversized_text_resources() {
        let frame = Frame::new(Message::Command(Command::AppendMessage {
            request_id: Id::new_v4().unwrap(),
            session_id: Id::new_v4().unwrap(),
            content: "x".repeat(protocol::MAX_TEXT_RESOURCE_BYTES + 1),
        }));

        let error = JsonCodec::default().encode_frame(&frame).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::TextResourceTooLarge);
    }

    #[test]
    fn rejects_oversized_unknown_event_data_at_the_json_boundary() {
        let frame = Frame::new(Message::Event(WireEvent {
            session_id: Id::new_v4().unwrap(),
            sequence: 1,
            event_id: Id::new_v4().unwrap(),
            occurred_at: WireTimestamp {
                seconds: 0,
                nanoseconds: 0,
            },
            previous_hash: None,
            hash: [0; 32],
            payload: WireEventPayload::Unknown {
                event_type: "FutureEvent".into(),
                data: format!(
                    "{{\"value\":\"{}\"}}",
                    "x".repeat(protocol::MAX_TEXT_RESOURCE_BYTES + 1)
                ),
            },
        }));
        let encoded = serde_json::to_vec(&frame).unwrap();
        assert!(encoded.len() < DEFAULT_MAX_FRAME_SIZE);

        let error = JsonCodec::default().decode_frame(&encoded).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::TextResourceTooLarge);
    }

    #[test]
    fn rejects_oversized_object_keys_at_the_json_boundary() {
        let encoded = format!(
            r#"{{"version":4,"message":{{"Error":{{"request_id":null,"error":{{"code":"invalid_request","message":"request is invalid"}}}}}},"{}":true}}"#,
            "x".repeat(protocol::MAX_TEXT_RESOURCE_BYTES + 1),
        )
        .into_bytes();
        assert!(encoded.len() < DEFAULT_MAX_FRAME_SIZE);

        let error = JsonCodec::default().decode_frame(&encoded).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::TextResourceTooLarge);
        assert_eq!(
            error.message(),
            "json text resource exceeds the protocol limit"
        );
    }

    #[test]
    fn queue_command_and_response_round_trip_through_the_json_codec() {
        let codec = JsonCodec::default();
        let session_id = Id::new_v4().unwrap();
        let request_id = Id::new_v4().unwrap();

        let command_frame = Frame::new(Message::Command(Command::EnqueueMessage {
            request_id,
            session_id,
            content: "hello queue".into(),
        }));
        assert_eq!(
            codec
                .decode_frame(&codec.encode(&command_frame).unwrap())
                .unwrap(),
            command_frame
        );

        let response_frame = Frame::new(Message::QueueAccepted(protocol::QueueAcceptedResponse {
            request_id: Some(request_id),
            item: protocol::WireQueueItemSummary {
                item_id: Id::new_v4().unwrap(),
                session_id,
                request_id,
                kind: protocol::WireQueueItemKind::Message,
                state: protocol::WireQueueItemState::Queued,
                position: 1,
                item_revision: 1,
                queue_revision: 1,
                created_at: WireTimestamp {
                    seconds: 0,
                    nanoseconds: 0,
                },
                updated_at: WireTimestamp {
                    seconds: 0,
                    nanoseconds: 0,
                },
                terminal_event_sequence: None,
            },
            replayed: false,
        }));
        assert_eq!(
            codec
                .decode_frame(&codec.encode(&response_frame).unwrap())
                .unwrap(),
            response_frame
        );
    }

    #[test]
    fn queue_frame_decoding_rejects_malformed_payload_and_unknown_state_tags() {
        let codec = JsonCodec::default();

        // Malformed: execute payload missing its required `program` field.
        let malformed_payload = br#"{"version":8,"message":{"Command":{"ReplaceQueueItem":{"request_id":"00000000-0000-0000-0000-000000000001","item_id":"00000000-0000-0000-0000-000000000002","expected_queue_revision":1,"expected_item_revision":1,"payload":{"Execute":{"workspace":"main","revision":"HEAD","arguments":[],"directory":null,"environment":{},"timeout_ms":1000,"output_limit":1024}}}}}}"#;
        assert_eq!(
            codec.decode_frame(malformed_payload).unwrap_err().kind(),
            ErrorKind::InvalidJson
        );

        // Unknown queue item state tag: the closed wire enum rejects it
        // during JSON deserialization, before frame validation runs.
        let unknown_state = br#"{"version":8,"message":{"QueueSnapshot":{"request_id":"00000000-0000-0000-0000-000000000001","items":[{"item_id":"00000000-0000-0000-0000-000000000002","session_id":"00000000-0000-0000-0000-000000000003","request_id":"00000000-0000-0000-0000-000000000001","kind":"message","state":"bogus","position":1,"item_revision":1,"queue_revision":1,"created_at":{"seconds":0,"nanoseconds":0},"updated_at":{"seconds":0,"nanoseconds":0},"terminal_event_sequence":null}],"queue_revision":1,"has_more":false}}}"#;
        assert_eq!(
            codec.decode_frame(unknown_state).unwrap_err().kind(),
            ErrorKind::InvalidJson
        );
    }

    mod proptests {
        use super::*;
        use proptest::prelude::*;

        #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
        struct SampleValue {
            text: String,
            count: i64,
            flag: bool,
            tags: Vec<String>,
            note: Option<String>,
        }

        proptest! {
            /// `decode(encode(value)) == value` for arbitrary structured
            /// values, through both the direct and length-delimited forms.
            #[test]
            fn decode_of_encode_round_trips_arbitrary_values(
                text in ".{0,64}",
                count in any::<i64>(),
                flag in any::<bool>(),
                tags in proptest::collection::vec(".{0,16}", 0..4),
                note in proptest::option::of(".{0,16}"),
            ) {
                let value = SampleValue { text, count, flag, tags, note };
                let codec = JsonCodec::default();

                let encoded = codec.encode(&value).unwrap();
                let decoded: SampleValue = codec.decode(&encoded).unwrap();
                prop_assert_eq!(&decoded, &value);

                let delimited = codec.encode_delimited(&value).unwrap();
                let decoded: SampleValue = codec.decode_delimited(&delimited).unwrap();
                prop_assert_eq!(decoded, value);
            }
        }
    }
}
