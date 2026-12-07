//! Error classification and translation to and from `hn-code-protocol` errors.
use crate::prelude::*;

use serde_json::error::Category;

/// Why a JSON body did not parse.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JsonFault {
    /// Not well-formed JSON: bad syntax, truncation or trailing characters.
    Syntax,
    /// Well-formed JSON of the wrong shape: a missing field, a wrong type or
    /// an invalid value.
    Data,
}

/// Classifies a serde_json failure, keeping it as the source.
pub(crate) fn json_error(error: serde_json::Error) -> Error {
    match error.classify() {
        Category::Data => codec_json_err!(
            Json {
                fault: JsonFault::Data
            },
            "json body has the wrong shape",
            error
        ),
        Category::Syntax | Category::Eof | Category::Io => codec_json_err!(
            Json {
                fault: JsonFault::Syntax
            },
            "json body is malformed",
            error
        ),
    }
}

/// Translates a protocol error, keeping it as the source.
pub(crate) fn from_protocol(error: protocol::Error) -> Error {
    let (kind, message) = match error.kind() {
        protocol::ErrorKind::InvalidHeader { fault } => {
            (ErrorKind::Header { fault }, "frame header is unreadable")
        }
        protocol::ErrorKind::Bound { field, reason } => {
            (ErrorKind::Bound { field, reason }, "field is out of bounds")
        }
        protocol::ErrorKind::Oversize { limit, actual } => {
            (ErrorKind::Oversize { limit, actual }, "body is too large")
        }
        protocol::ErrorKind::Encode => (ErrorKind::Encode, "body encoding failed"),
        protocol::ErrorKind::InvalidBody => (
            ErrorKind::Json {
                fault: JsonFault::Data,
            },
            "body is invalid",
        ),
    };
    error_base::translate(error, kind, message)
}

/// Wraps a serde_json encoding failure as a protocol `Encode` error.
pub(crate) fn encode_failure(error: serde_json::Error) -> protocol::Error {
    let error = codec_json_err!(Encode, "json body encoding failed", error);
    error_base::translate(
        error,
        protocol::ErrorKind::Encode,
        "json body encoding failed",
    )
}
