#![forbid(unsafe_code)]

use json_base::serde_json;
use serde_base::serde::{Serialize, de::DeserializeOwned};

pub const DEFAULT_MAX_FRAME_SIZE: usize = 1024 * 1024;

error_base::define_error!(
    Error,
    ErrorKind {
        FrameTooLarge,
        InvalidJson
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

    /// Encodes one length-delimited JSON frame using a four-byte big-endian
    /// length prefix. The JSON payload itself remains canonical and unpadded.
    pub fn encode_delimited<T: Serialize>(&self, value: &T) -> Result<Vec<u8>, Error> {
        let payload = self.encode(value)?;
        let length = u32::try_from(payload.len())
            .map_err(|_| Error::new(ErrorKind::FrameTooLarge, "JSON frame exceeds u32 length"))?;
        let mut frame = Vec::with_capacity(payload.len() + 4);
        frame.extend_from_slice(&length.to_be_bytes());
        frame.extend_from_slice(&payload);
        Ok(frame)
    }

    pub fn decode_delimited<T: DeserializeOwned>(&self, frame: &[u8]) -> Result<T, Error> {
        let length = frame
            .get(..4)
            .ok_or_else(|| Error::new(ErrorKind::InvalidJson, "JSON frame has no length prefix"))?;
        let length = u32::from_be_bytes(length.try_into().expect("slice length checked")) as usize;
        let payload = frame
            .get(4..)
            .ok_or_else(|| Error::new(ErrorKind::InvalidJson, "JSON frame has no payload"))?;
        if payload.len() != length {
            return Err(Error::new(
                ErrorKind::InvalidJson,
                "JSON frame length is invalid",
            ));
        }
        self.decode(payload)
    }

    fn check_size(&self, size: usize) -> Result<(), Error> {
        if size > self.max_frame_size {
            return Err(Error::new(
                ErrorKind::FrameTooLarge,
                format!("JSON frame is larger than {} bytes", self.max_frame_size),
            ));
        }
        Ok(())
    }
}

fn json_error(error: serde_json::Error) -> Error {
    Error::new_with_source(
        ErrorKind::InvalidJson,
        "JSON encoding failed",
        Some(Box::new(error)),
    )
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
        assert_eq!(codec.decode::<Frame>(&encoded).unwrap(), frame);
        let delimited = codec.encode_delimited(&frame).unwrap();
        assert_eq!(codec.decode_delimited::<Frame>(&delimited).unwrap(), frame);

        let event_frame = Frame::new(Message::Event(event));
        assert_eq!(
            codec
                .decode::<Frame>(&codec.encode(&event_frame).unwrap())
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
                .decode::<Frame>(&codec.encode(&command_frame).unwrap())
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
}
