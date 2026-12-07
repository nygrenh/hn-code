//! The 16-byte L2 frame header (S3-2 §1.3).
use crate::prelude::*;

use std::fmt;

use serde::{Deserialize, Serialize};

/// Encoded header length.
pub const HEADER_LEN: usize = 16;
/// Header layout version.
pub const HEADER_VERSION: u8 = 1;
/// Largest secure-channel plaintext (`hn-code-secure-channel::MAX_PLAINTEXT_SIZE`).
pub const MAX_PLAINTEXT: usize = 65_511;
/// Largest body of any frame: `MAX_PLAINTEXT - HEADER_LEN`.
pub const MAX_BODY: usize = MAX_PLAINTEXT - HEADER_LEN;
/// Largest body accepted on an unpaired connection.
pub const UNPAIRED_MAX_BODY: usize = 4_096;

/// Why a header could not be read; the connection is closed (S3-2 §7.1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeaderFault {
    /// Fewer than [`HEADER_LEN`] bytes.
    Truncated,
    /// `hver` is not [`HEADER_VERSION`].
    Version(u8),
    /// `len` disagrees with the plaintext length, or padding is not zero.
    Length,
}

/// Request/response correlation id; `0` on pushes and one-way notices.
#[derive(
    Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize,
)]
pub struct Corr(pub u32);

/// Client-chosen subscription id; `0` outside `Subscribe*` and pushes.
#[derive(
    Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize,
)]
pub struct SubId(pub u32);

/// Header flag bits. Reserved bits are kept so a receiver can report them.
#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub struct FrameFlags(u8);

impl FrameFlags {
    /// Zero padding follows the body (reserved for relay traffic shaping).
    pub const PADDED: Self = Self(0b01);
    /// A receiver that does not know the kind must fail (S3-2 §6.2).
    pub const MUST_UNDERSTAND: Self = Self(0b10);
    const KNOWN: u8 = 0b11;

    /// No flags set.
    pub const fn empty() -> Self {
        Self(0)
    }

    /// Wraps raw flag bits, including reserved ones.
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits)
    }

    /// Returns the raw flag bits.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Whether every bit of `other` is set.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Returns these flags with `other` also set.
    #[must_use]
    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether any reserved bit (2-7) is set.
    pub const fn has_reserved(self) -> bool {
        self.0 & !Self::KNOWN != 0
    }
}

impl fmt::Debug for FrameFlags {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "FrameFlags({:#04x})", self.0)
    }
}

/// A decoded frame header.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameHeader {
    /// Header flags.
    pub flags: FrameFlags,
    /// Message kind.
    pub kind: Kind,
    /// Correlation id.
    pub corr: Corr,
    /// Subscription id.
    pub sub: SubId,
    /// Body length in bytes.
    pub len: u32,
}

impl FrameHeader {
    /// Encodes the header as 16 big-endian bytes with `hver = 1`.
    pub fn to_bytes(&self) -> [u8; HEADER_LEN] {
        let mut bytes = [0_u8; HEADER_LEN];
        let kind = self.kind.get().to_be_bytes();
        let corr = self.corr.0.to_be_bytes();
        let sub = self.sub.0.to_be_bytes();
        let len = self.len.to_be_bytes();
        for (slot, byte) in bytes.iter_mut().zip(
            [HEADER_VERSION, self.flags.bits()]
                .into_iter()
                .chain(kind)
                .chain(corr)
                .chain(sub)
                .chain(len),
        ) {
            *slot = byte;
        }
        bytes
    }

    /// Decodes 16 header bytes.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidHeader`] with [`HeaderFault::Version`] when
    /// `hver` is not 1. Reserved flag bits are not an error here.
    pub fn from_bytes(bytes: &[u8; HEADER_LEN]) -> Result<Self, Error> {
        let [
            hver,
            flags,
            k0,
            k1,
            c0,
            c1,
            c2,
            c3,
            s0,
            s1,
            s2,
            s3,
            l0,
            l1,
            l2,
            l3,
        ] = *bytes;
        if hver != HEADER_VERSION {
            return Err(protocol_err!(
                InvalidHeader {
                    fault: HeaderFault::Version(hver)
                },
                "unsupported frame header version"
            ));
        }
        Ok(Self {
            flags: FrameFlags::from_bits(flags),
            kind: Kind::new(u16::from_be_bytes([k0, k1])),
            corr: Corr(u32::from_be_bytes([c0, c1, c2, c3])),
            sub: SubId(u32::from_be_bytes([s0, s1, s2, s3])),
            len: u32::from_be_bytes([l0, l1, l2, l3]),
        })
    }
}

/// Splits a whole frame (one secure-channel plaintext) into header and body.
///
/// Without `PADDED`, `len` must equal the remaining length. With `PADDED`,
/// `len` may be shorter and the rest must be zero bytes.
///
/// # Errors
///
/// Returns [`ErrorKind::InvalidHeader`] for a truncated header, a wrong
/// `hver` or a `len`/padding mismatch. These are the "header unreadable"
/// cases that close the connection (S3-2 §7.1).
pub fn split_frame(frame: &[u8]) -> Result<(FrameHeader, &[u8]), Error> {
    let (head, rest) = frame
        .split_first_chunk::<HEADER_LEN>()
        .ok_or_else(|| header_fault(HeaderFault::Truncated, "frame is shorter than its header"))?;
    let header = FrameHeader::from_bytes(head)?;
    let len = usize::try_from(header.len)
        .map_err(|_error| header_fault(HeaderFault::Length, "frame length does not fit"))?;
    let padded = header.flags.contains(FrameFlags::PADDED);
    let (body, padding) = rest
        .split_at_checked(len)
        .ok_or_else(|| header_fault(HeaderFault::Length, "frame length exceeds the frame"))?;
    if !padding.is_empty() && (!padded || padding.iter().any(|byte| *byte != 0)) {
        return Err(header_fault(
            HeaderFault::Length,
            "frame length does not match the frame",
        ));
    }
    Ok((header, body))
}

fn header_fault(fault: HeaderFault, message: &'static str) -> Error {
    protocol_err!(InvalidHeader { fault }, message)
}
