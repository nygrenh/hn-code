use crate::prelude::*;

use std::io::{self, Read, Write};

use crate::file;

/// Encodes one bounded, validated frame.
///
/// # Errors
/// Invalid data or a frame exceeding the size bound.
/// # Panics
/// Does not panic.
pub fn encode(envelope: &Envelope) -> Result<Vec<u8>, Error> {
    validate(envelope)?;
    let mut body = vec![0; MAX_FRAME_BYTES];
    let encoded = postcard::to_slice(envelope, &mut body)
        .map_err(|source| frame_err!(InvalidEncoding, "cannot encode frame", source))?;
    let len = encoded.len();
    let mut out = Vec::with_capacity(len + 4);
    out.extend_from_slice(&(len as u32).to_be_bytes());
    out.extend_from_slice(encoded);
    Ok(out)
}

/// Decodes exactly one bounded frame.
///
/// # Errors
/// Invalid length, encoding, or message.
/// # Panics
/// Does not panic.
pub fn decode(bytes: &[u8]) -> Result<Envelope, Error> {
    let (header, body) = bytes
        .split_at_checked(4)
        .ok_or_else(|| frame_err!(Truncated, "missing frame header"))?;
    let header = header
        .try_into()
        .map_err(|source| frame_err!(Truncated, "invalid header", source))?;
    let len = checked_length(header)?;
    if body.len() != len {
        return Err(frame_err!(Truncated, "frame length mismatch"));
    }
    let (value, remaining): (Envelope, &[u8]) = postcard::take_from_bytes(body)
        .map_err(|source| frame_err!(InvalidEncoding, "cannot decode frame", source))?;
    if !remaining.is_empty() {
        return Err(frame_err!(InvalidEncoding, "trailing frame data"));
    }
    validate(&value)?;
    Ok(value)
}

fn checked_length(header: [u8; 4]) -> Result<usize, Error> {
    let len = u32::from_be_bytes(header) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(frame_err!(TooLarge, "invalid frame size"));
    }
    Ok(len)
}

fn read_exact(reader: &mut impl Read, bytes: &mut [u8]) -> Result<(), Error> {
    reader.read_exact(bytes).map_err(|source| {
        if source.kind() == io::ErrorKind::UnexpectedEof {
            frame_err!(Truncated, "incomplete frame", source)
        } else {
            frame_err!(Io, "cannot read frame", source)
        }
    })
}

/// Reads one frame. Caller owns the blocking I/O deadline.
///
/// # Errors
/// I/O, premature EOF, or malformed frame. Stream must be abandoned on error.
/// # Panics
/// Does not panic.
pub fn read_frame(reader: &mut impl Read) -> Result<Envelope, Error> {
    let mut header = [0; 4];
    read_exact(reader, &mut header)?;
    let len = checked_length(header)?;
    let mut bytes = vec![0; len];
    read_exact(reader, &mut bytes)?;
    let mut frame = header.to_vec();
    frame.extend_from_slice(&bytes);
    decode(&frame)
}

/// Writes and flushes one frame. Caller owns the blocking I/O deadline.
///
/// # Errors
/// Encoding or I/O error. Stream may contain a partial frame on failure.
/// # Panics
/// Does not panic.
pub fn write_frame(writer: &mut impl Write, value: &Envelope) -> Result<(), Error> {
    let bytes = encode(value)?;
    writer
        .write_all(&bytes)
        .map_err(|source| frame_err!(Io, "cannot write frame", source))?;
    writer
        .flush()
        .map_err(|source| frame_err!(Io, "cannot flush frame", source))
}

pub(crate) fn validate(frame: &Envelope) -> Result<(), Error> {
    validate_message(&frame.message)
}

fn validate_message(message: &Message) -> Result<(), Error> {
    match message {
        Message::Call { name, args, .. }
            if name.is_empty() || name.len() > 256 || args.len() > MAX_TEXT_BYTES =>
        {
            Err(frame_err!(TooLarge, "invalid call size"))
        }
        Message::Print { bytes, .. }
            if bytes.len() > MAX_CHUNK_BYTES || std::str::from_utf8(bytes).is_err() =>
        {
            Err(frame_err!(InvalidChunk, "invalid print chunk"))
        }
        Message::TransferChunk { bytes, .. } if bytes.len() > MAX_CHUNK_BYTES => {
            Err(frame_err!(InvalidChunk, "oversized chunk"))
        }
        Message::Blocked { call_ids, .. }
            if call_ids.is_empty() || call_ids.windows(2).any(|w| !matches!(w, [a,b] if a < b)) =>
        {
            Err(frame_err!(InvalidEncoding, "invalid pending call ids"))
        }
        Message::Results { items }
            if items.is_empty()
                || items
                    .windows(2)
                    .any(|w| !matches!(w, [a,b] if a.call_id < b.call_id)) =>
        {
            Err(frame_err!(InvalidEncoding, "invalid result ids"))
        }
        Message::Terminal {
            diagnostic: Some(message),
            ..
        }
        | Message::CheckDiagnostic { message }
            if message.len() > MAX_FRAME_BYTES / 2 =>
        {
            Err(frame_err!(TooLarge, "oversized diagnostic"))
        }
        Message::Run {
            source_bytes,
            catalog_bytes,
            max_output_bytes,
            ..
        } if *source_bytes as usize > MAX_SOURCE_BYTES
            || *catalog_bytes as usize > MAX_TEXT_BYTES
            || *max_output_bytes == 0
            || *max_output_bytes > MAX_PRINT_BYTES =>
        {
            Err(frame_err!(TooLarge, "oversized run input"))
        }
        Message::Run {
            files: Some(files), ..
        } => file::validate_start(files),
        Message::File { request, .. } => file::validate_request(request),
        Message::FileResult { result, .. } => file::validate_result(result),
        _ => Ok(()),
    }
}

pub(crate) fn encode_payload<T: serde::Serialize>(
    value: &T,
    limit: usize,
) -> Result<Vec<u8>, Error> {
    let mut buffer = vec![0; limit.min(MAX_TEXT_BYTES)];
    let len = postcard::to_slice(value, &mut buffer)
        .map_err(|source| frame_err!(InvalidEncoding, "cannot encode payload", source))?
        .len();
    buffer.truncate(len);
    Ok(buffer)
}

pub(crate) fn decode_payload<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
    limit: usize,
) -> Result<T, Error> {
    if bytes.len() > limit.min(MAX_TEXT_BYTES) {
        return Err(frame_err!(TooLarge, "oversized payload"));
    }
    let (value, remaining) = postcard::take_from_bytes(bytes)
        .map_err(|source| frame_err!(InvalidEncoding, "cannot decode payload", source))?;
    if !remaining.is_empty() {
        return Err(frame_err!(InvalidEncoding, "trailing payload bytes"));
    }
    Ok(value)
}

pub(crate) fn validate_kind(kind: TransferKind, message: &Message) -> Result<(), Error> {
    if matches!(
        (kind, message),
        (
            TransferKind::Args,
            Message::Call { .. } | Message::Blocked { .. }
        ) | (TransferKind::Result, Message::Results { .. })
            | (
                TransferKind::State,
                Message::State { .. } | Message::StateResult { .. }
            )
            | (
                TransferKind::File,
                Message::File { .. } | Message::FileResult { .. }
            )
            | (TransferKind::Output, Message::Print { .. })
    ) {
        Ok(())
    } else {
        Err(frame_err!(Protocol, "invalid transferred message kind"))
    }
}

/// Encodes a logical message for a chunked body transfer under the provided limit.
///
/// # Errors
/// Invalid transfer kind or oversized payload.
/// # Panics
/// Does not panic.
pub fn encode_message(
    kind: TransferKind,
    message: &Message,
    limit: usize,
) -> Result<Vec<u8>, Error> {
    validate_kind(kind, message)?;
    validate_message(message)?;
    encode_payload(message, limit)
}

/// Decodes a fully assembled logical message under the provided limit.
///
/// # Errors
/// Invalid transfer kind, encoding or oversized payload.
/// # Panics
/// Does not panic.
pub fn decode_message(kind: TransferKind, bytes: &[u8], limit: usize) -> Result<Message, Error> {
    let message = decode_payload(bytes, limit)?;
    validate_kind(kind, &message)?;
    validate_message(&message)?;
    Ok(message)
}

pub(crate) fn bounded_vec<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    limited_vec(deserializer, usize::MAX)
}

/// Reads a sequence of at most `limit` items that also fits the memory budget.
pub(crate) fn limited_vec<'de, D, T>(deserializer: D, limit: usize) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    struct Visitor<T>(usize, std::marker::PhantomData<T>);

    impl<'de, T: serde::Deserialize<'de>> serde::de::Visitor<'de> for Visitor<T> {
        type Value = Vec<T>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a bounded sequence")
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut sequence: A,
        ) -> Result<Vec<T>, A::Error> {
            let capacity_limit = self.0.min(MAX_TEXT_BYTES / std::mem::size_of::<T>().max(1));
            if sequence
                .size_hint()
                .is_some_and(|size| size > capacity_limit)
            {
                return Err(serde::de::Error::custom("sequence exceeds memory budget"));
            }
            let mut items = Vec::new();
            while let Some(item) = sequence.next_element()? {
                if items.len() >= capacity_limit {
                    return Err(serde::de::Error::custom("sequence exceeds memory budget"));
                }
                items.push(item);
            }
            Ok(items)
        }
    }

    deserializer.deserialize_seq(Visitor(limit, std::marker::PhantomData))
}
