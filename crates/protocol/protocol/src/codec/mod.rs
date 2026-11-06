//! The [`Codec`] trait and the frame helpers every codec shares (S3-2 §9.2).
use crate::prelude::*;

use std::fmt;

use crate::header::{Corr, FrameFlags, FrameHeader, HEADER_LEN, MAX_BODY, SubId, split_frame};
use crate::kind::Direction;
use crate::msg::error::{ErrorDetail, InvalidFrameReason};
use crate::size::check_frame_fit;
use crate::types::WireBytes;
use crate::validate::BoundReason;

/// Header fields chosen by the sender; `kind` and `len` come from the body.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FrameHeaderParts {
    /// Flags (normally empty).
    pub flags: FrameFlags,
    /// Correlation id.
    pub corr: Corr,
    /// Subscription id.
    pub sub: SubId,
}

/// An encoded frame: header and body, ready for the secure channel.
///
/// `Debug` prints the length only: frames are never logged raw (S3-2 §8.3).
#[derive(Clone, Eq, PartialEq)]
pub struct FrameBytes(Vec<u8>);

impl fmt::Debug for FrameBytes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "FrameBytes(len={})", self.0.len())
    }
}

impl FrameBytes {
    /// Borrows the frame bytes.
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }

    /// Returns the frame bytes.
    pub fn into_vec(self) -> Vec<u8> {
        self.0
    }

    /// Frame length including the header.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the frame is empty (never for a built frame).
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl AsRef<[u8]> for FrameBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl From<FrameBytes> for Vec<u8> {
    fn from(frame: FrameBytes) -> Self {
        frame.0
    }
}

/// What the receiver expects.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DecodeContext {
    /// Direction of the incoming frame.
    pub direction: Direction,
    /// Negotiated `max_body` (4 096 when unpaired).
    pub max_body: usize,
}

/// Why a frame with a readable header has no usable body.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BodyFault {
    /// Answer with `invalid_frame{reason}`.
    Frame(InvalidFrameReason),
    /// Answer with `invalid_request{field, reason}`.
    Invalid {
        /// Offending field.
        field: &'static str,
        /// Why.
        reason: BoundReason,
    },
}

impl BodyFault {
    /// The RPC error detail for this fault.
    pub fn to_detail(&self) -> ErrorDetail {
        match self {
            Self::Frame(reason) => ErrorDetail::InvalidFrame { reason: *reason },
            Self::Invalid { field, reason } => ErrorDetail::InvalidRequest {
                field: (*field).to_owned(),
                reason: (*reason).into(),
            },
        }
    }
}

/// A decoded frame. Once the header parsed, decoding never loses it, so every
/// failure can be answered with an error frame (S3-2 §7.1).
#[derive(Debug, Eq, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "passive wire DTO; no performance requirement in scope"
)]
pub enum Decoded {
    /// A known kind with a valid body.
    Known {
        /// The header.
        header: FrameHeader,
        /// The body.
        body: Body,
    },
    /// A kind this build does not know; see `MUST_UNDERSTAND` (S3-2 §6.2).
    Unknown {
        /// The header.
        header: FrameHeader,
        /// The raw body (`Debug` prints its length only).
        bytes: WireBytes,
    },
    /// A readable header with an unusable body.
    BodyError {
        /// The header.
        header: FrameHeader,
        /// Why.
        reason: BodyFault,
    },
}

/// What a codec's body decoder reports for one known kind.
///
/// `Ok(None)` means the kind has no body type in that direction.
pub type BodyOutcome = Result<Option<Body>, InvalidFrameReason>;

/// A body codec (postcard or JSON). Open trait; object-safe.
///
/// Implementations run [`Validate`] before encoding and after decoding, and
/// use [`encode_frame`] / [`decode_frame`] for the header.
pub trait Codec: Send + Sync {
    /// Encodes `body` into a whole frame.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Bound`] when the body fails [`Validate`],
    /// [`ErrorKind::Encode`] when serialization fails, and
    /// [`ErrorKind::Oversize`] when the encoded body exceeds `max_body`
    /// (the caller then switches to a blob, S4 R-14).
    fn encode(
        &self,
        parts: FrameHeaderParts,
        body: &Body,
        max_body: usize,
    ) -> Result<FrameBytes, Error>;

    /// Decodes one whole frame.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidHeader`] only when the header is
    /// unreadable (the connection closes); every other failure is a
    /// [`Decoded::BodyError`] or [`Decoded::Unknown`].
    fn decode(&self, frame: &[u8], context: DecodeContext) -> Result<Decoded, Error>;
}

/// Prepends the header to an encoded body.
///
/// # Errors
///
/// Returns [`ErrorKind::Oversize`] when `body` exceeds `max_body` or
/// [`MAX_BODY`].
pub fn encode_frame(
    parts: FrameHeaderParts,
    kind: Kind,
    body: &[u8],
    max_body: usize,
) -> Result<FrameBytes, Error> {
    check_frame_fit(body.len(), max_body)?;
    let len = u32::try_from(body.len()).map_err(|_error| {
        protocol_err!(
            Oversize {
                limit: MAX_BODY,
                actual: body.len()
            },
            "frame body is too large"
        )
    })?;
    let header = FrameHeader {
        flags: parts.flags,
        kind,
        corr: parts.corr,
        sub: parts.sub,
        len,
    };
    let mut frame = Vec::with_capacity(HEADER_LEN + body.len());
    frame.extend_from_slice(&header.to_bytes());
    frame.extend_from_slice(body);
    Ok(FrameBytes(frame))
}

/// Splits and checks a frame, then decodes its body with `decode_body`.
///
/// Order: header ([`split_frame`]), reserved flags, `len` against
/// [`MAX_BODY`] and `max_body`, kind and direction, body decode, [`Validate`].
///
/// # Errors
///
/// Returns [`ErrorKind::InvalidHeader`] when the header is unreadable.
pub fn decode_frame<F>(
    frame: &[u8],
    context: DecodeContext,
    decode_body: F,
) -> Result<Decoded, Error>
where
    F: FnOnce(Kind, Direction, &[u8]) -> BodyOutcome,
{
    let (header, body) = split_frame(frame)?;
    let fault = |reason| Decoded::BodyError {
        header,
        reason: BodyFault::Frame(reason),
    };
    if header.flags.has_reserved() {
        return Ok(fault(InvalidFrameReason::RESERVED_FLAGS));
    }
    if body.len() > MAX_BODY {
        return Ok(fault(InvalidFrameReason::LENGTH));
    }
    if body.len() > context.max_body {
        return Ok(fault(InvalidFrameReason::OVERSIZE));
    }
    let Some(info) = header.kind.info() else {
        if matches!(header.kind.get(), 0x0000 | 0xFFFF) {
            return Ok(fault(InvalidFrameReason::UNEXPECTED_KIND));
        }
        return Ok(Decoded::Unknown {
            header,
            bytes: WireBytes::new(body.to_vec()),
        });
    };
    if !info.direction.allows(context.direction) {
        return Ok(fault(InvalidFrameReason::UNEXPECTED_KIND));
    }
    let decoded = match decode_body(header.kind, context.direction, body) {
        Ok(Some(decoded)) => decoded,
        Ok(None) => return Ok(fault(InvalidFrameReason::UNEXPECTED_KIND)),
        Err(reason) => return Ok(fault(reason)),
    };
    if let Err(error) = decoded.validate() {
        let reason = match error.kind() {
            ErrorKind::Bound { field, reason } => BodyFault::Invalid { field, reason },
            _ => BodyFault::Frame(InvalidFrameReason::BODY_DECODE),
        };
        return Ok(Decoded::BodyError { header, reason });
    }
    Ok(Decoded::Known {
        header,
        body: decoded,
    })
}
