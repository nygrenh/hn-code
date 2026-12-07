use crate::prelude::*;

use std::{fmt, str::FromStr};

/// Media types accepted for stored blobs. Others are rejected at upload.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MediaType {
    /// `text/plain; charset=utf-8`
    TextPlain,
    /// `text/markdown`
    TextMarkdown,
    /// `application/json`
    Json,
    /// `application/vnd.hn-code.diff+postcard`
    HnCodeDiff,
    /// `application/octet-stream`
    OctetStream,
    /// `image/png`
    Png,
    /// `image/jpeg`
    Jpeg,
    /// `image/webp`
    Webp,
    /// `application/pdf`
    Pdf,
}

impl MediaType {
    /// Every allowed media type.
    pub const ALL: [Self; 9] = [
        Self::TextPlain,
        Self::TextMarkdown,
        Self::Json,
        Self::HnCodeDiff,
        Self::OctetStream,
        Self::Png,
        Self::Jpeg,
        Self::Webp,
        Self::Pdf,
    ];

    /// Returns the canonical media type string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TextPlain => "text/plain; charset=utf-8",
            Self::TextMarkdown => "text/markdown",
            Self::Json => "application/json",
            Self::HnCodeDiff => "application/vnd.hn-code.diff+postcard",
            Self::OctetStream => "application/octet-stream",
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Pdf => "application/pdf",
        }
    }

    /// Returns the append-only one-byte code used in on-disk staging records.
    pub const fn code(self) -> u8 {
        match self {
            Self::TextPlain => 1,
            Self::TextMarkdown => 2,
            Self::Json => 3,
            Self::HnCodeDiff => 4,
            Self::OctetStream => 5,
            Self::Png => 6,
            Self::Jpeg => 7,
            Self::Webp => 8,
            Self::Pdf => 9,
        }
    }

    /// Maps a [`Self::code`] back to its media type.
    ///
    /// # Errors
    /// Returns [`ErrorKind::InvalidMediaType`] for an unassigned code.
    pub fn from_code(code: u8) -> Result<Self, Error> {
        Self::ALL
            .into_iter()
            .find(|media| media.code() == code)
            .ok_or_else(|| blobs_err!(InvalidMediaType, "media type code is not allowed"))
    }
}

impl fmt::Display for MediaType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for MediaType {
    type Err = Error;

    /// Parses an exact canonical media type string.
    fn from_str(text: &str) -> Result<Self, Error> {
        Self::ALL
            .into_iter()
            .find(|media| media.as_str() == text)
            .ok_or_else(|| blobs_err!(InvalidMediaType, "media type is not allowed"))
    }
}
