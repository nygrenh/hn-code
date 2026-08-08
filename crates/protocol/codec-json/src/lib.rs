#![forbid(unsafe_code)]

use json_base::serde_json;
use serde_base::serde::{Serialize, de::DeserializeOwned};

pub const DEFAULT_MAX_FRAME_SIZE: usize = 1024 * 1024;

error_base::define_error!(
    Error,
    ErrorKind,
    codec_json_err {
        FrameTooLarge,
        InvalidJson,
        UnsupportedVersion,
    }
);

#[derive(Clone, Copy, Debug)]
pub struct JsonCodec {
    max_frame_size: usize,
}

impl Default for JsonCodec {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_FRAME_SIZE)
    }
}

impl JsonCodec {
    pub const fn new(max_frame_size: usize) -> Self {
        Self { max_frame_size }
    }

    pub fn encode<T: Serialize>(&self, value: &T) -> Result<Vec<u8>, Error> {
        let bytes = serde_json::to_vec(value).map_err(json_error)?;
        self.check_size(bytes.len())?;
        Ok(bytes)
    }

    pub fn decode<T: DeserializeOwned>(&self, bytes: &[u8]) -> Result<T, Error> {
        self.check_size(bytes.len())?;
        serde_json::from_slice(bytes).map_err(json_error)
    }

    pub fn decode_frame(&self, bytes: &[u8]) -> Result<protocol::Frame, Error> {
        self.check_size(bytes.len())?;
        let value: serde_json::Value = serde_json::from_slice(bytes).map_err(json_error)?;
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
        serde_json::from_slice(bytes).map_err(json_error)
    }

    /// Encodes one length-delimited JSON frame using a four-byte big-endian
    /// length prefix. The JSON payload itself remains canonical and unpadded.
    pub fn encode_delimited<T: Serialize>(&self, value: &T) -> Result<Vec<u8>, Error> {
        let payload = self.encode(value)?;
        let length = u32::try_from(payload.len())
            .map_err(|_| codec_json_err!(FrameTooLarge, "JSON frame exceeds u32 length"))?;
        let mut frame = Vec::with_capacity(payload.len() + 4);
        frame.extend_from_slice(&length.to_be_bytes());
        frame.extend_from_slice(&payload);
        Ok(frame)
    }

    pub fn decode_delimited<T: DeserializeOwned>(&self, frame: &[u8]) -> Result<T, Error> {
        let length = frame
            .get(..4)
            .ok_or_else(|| codec_json_err!(InvalidJson, "JSON frame has no length prefix"))?;
        let length = u32::from_be_bytes(length.try_into().expect("slice length checked")) as usize;
        let payload = frame
            .get(4..)
            .ok_or_else(|| codec_json_err!(InvalidJson, "JSON frame has no payload"))?;
        if payload.len() != length {
            return Err(codec_json_err!(InvalidJson, "JSON frame length is invalid",));
        }
        self.decode(payload)
    }

    pub fn decode_delimited_frame(&self, frame: &[u8]) -> Result<protocol::Frame, Error> {
        let length = frame
            .get(..4)
            .ok_or_else(|| codec_json_err!(InvalidJson, "JSON frame has no length prefix"))?;
        let length = u32::from_be_bytes(length.try_into().expect("slice length checked")) as usize;
        let payload = frame
            .get(4..)
            .ok_or_else(|| codec_json_err!(InvalidJson, "JSON frame has no payload"))?;
        if payload.len() != length {
            return Err(codec_json_err!(InvalidJson, "JSON frame length is invalid"));
        }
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

fn json_error(error: serde_json::Error) -> Error {
    codec_json_err!(InvalidJson, "JSON encoding failed", error,)
}

pub mod prelude {
    pub use crate::{DEFAULT_MAX_FRAME_SIZE, Error, ErrorKind, JsonCodec};
}

pub mod re_exports {
    pub use json_base::serde_json;
}

#[cfg(test)]
mod tests {
    use super::*;
    use id_base::Id;
    use protocol::{
        Command, Cursor, Frame, Message, ResumeRequest, WireEvent, WireEventPayload, WireTimestamp,
    };

    #[test]
    fn round_trips_versioned_sync_frame() {
        let session_id = Id::new_v4();
        let event = WireEvent {
            session_id,
            sequence: 1,
            event_id: Id::new_v4(),
            occurred_at: WireTimestamp {
                seconds: 2,
                nanoseconds: 3,
            },
            previous_hash: None,
            hash: [7; 32],
            payload: WireEventPayload::SessionStarted,
        };
        let frame = Frame::new(Message::Resume(ResumeRequest {
            request_id: Id::new_v4(),
            session_id,
            cursor: Cursor::beginning(),
        }));
        let codec = JsonCodec::default();
        let encoded = codec.encode(&frame).unwrap();
        assert_eq!(codec.decode_frame(&encoded).unwrap(), frame);
        let delimited = codec.encode_delimited(&frame).unwrap();
        assert_eq!(codec.decode_delimited_frame(&delimited).unwrap(), frame);

        let event_frame = Frame::new(Message::Event(event));
        assert_eq!(
            codec
                .decode_frame(&codec.encode(&event_frame).unwrap())
                .unwrap(),
            event_frame
        );

        let command = Command::AppendMessage {
            request_id: Id::new_v4(),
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
    }

    #[test]
    fn rejects_oversized_frames() {
        let codec = JsonCodec::new(2);
        let error = codec
            .encode(&Frame::new(Message::Error {
                request_id: None,
                message: "too large".into(),
            }))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::FrameTooLarge);
    }

    #[test]
    fn rejects_unsupported_versions_during_frame_decoding() {
        let codec = JsonCodec::default();
        let error = codec
            .decode_frame(
                br#"{"version":99,"message":{"Error":{"request_id":null,"message":"future"}}}"#,
            )
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnsupportedVersion);
        assert!(error.message().contains("99"));
    }

    #[test]
    fn preserves_unknown_event_payloads() {
        let codec = JsonCodec::default();
        let encoded = br#"{"version":1,"message":{"Event":{"session_id":"00000000-0000-0000-0000-000000000001","sequence":2,"event_id":"00000000-0000-0000-0000-000000000002","occurred_at":{"seconds":2,"nanoseconds":3},"previous_hash":null,"hash":[7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7],"payload":{"type":"FutureEvent","data":{"new_field":true,"count":3}}}}}"#;
        let frame = codec.decode_frame(encoded).unwrap();
        let Message::Event(event) = frame.message else {
            panic!("expected event frame");
        };
        assert_eq!(
            event.payload,
            WireEventPayload::Unknown {
                event_type: "FutureEvent".into(),
                data: r#"{"new_field":true,"count":3}"#.into(),
            }
        );
        assert_eq!(
            codec.encode(&Frame::new(Message::Event(event))).unwrap(),
            encoded
        );
    }

    #[test]
    fn current_frame_has_stable_json_vector() {
        let frame = Frame::new(Message::Error {
            request_id: None,
            message: "ok".into(),
        });
        let encoded = JsonCodec::default().encode(&frame).unwrap();
        assert_eq!(
            encoded,
            br#"{"version":1,"message":{"Error":{"request_id":null,"message":"ok"}}}"#
        );
    }
}
