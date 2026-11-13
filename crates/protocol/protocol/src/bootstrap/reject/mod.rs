//! `Reject` (0x0003) and its codes.
use crate::prelude::*;

use id_base::MasterId;
use serde::{Deserialize, Serialize};

use super::{CodecName, MAX_CAPABILITY, MAX_CODECS, ProtocolRange};
use crate::validate::{list, text};

const MAX_REJECT_MESSAGE: usize = 256;

/// Known `Reject` codes (S3-2 §2.4).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RejectReason {
    /// Bad first frame.
    InvalidHello,
    /// No Hello in time.
    HelloTimeout,
    /// No protocol overlap.
    UnsupportedVersion,
    /// No codec overlap.
    UnsupportedCodec,
    /// `master_id` names another master.
    WrongMaster,
    /// Known, revoked key.
    Unauthorized,
    /// Unpaired cap or throttle hit.
    Busy,
    /// Server shutting down.
    Shutdown,
}

impl RejectReason {
    const ALL: [Self; 8] = [
        Self::InvalidHello,
        Self::HelloTimeout,
        Self::UnsupportedVersion,
        Self::UnsupportedCodec,
        Self::WrongMaster,
        Self::Unauthorized,
        Self::Busy,
        Self::Shutdown,
    ];

    /// The wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidHello => "invalid_hello",
            Self::HelloTimeout => "hello_timeout",
            Self::UnsupportedVersion => "unsupported_version",
            Self::UnsupportedCodec => "unsupported_codec",
            Self::WrongMaster => "wrong_master",
            Self::Unauthorized => "unauthorized",
            Self::Busy => "busy",
            Self::Shutdown => "shutdown",
        }
    }
}

/// A `Reject` code; unknown codes are kept.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RejectCode(String);

impl RejectCode {
    /// Wraps a reject code.
    pub fn new(code: impl Into<String>) -> Self {
        Self(code.into())
    }

    /// Borrows the reject code.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The known reason, if any.
    pub fn reason(&self) -> Option<RejectReason> {
        RejectReason::ALL
            .into_iter()
            .find(|reason| reason.as_str() == self.0)
    }
}

impl From<RejectReason> for RejectCode {
    fn from(reason: RejectReason) -> Self {
        Self::new(reason.as_str())
    }
}

/// S→C refusal (0x0003), followed by close.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Reject {
    /// Reason code.
    pub code: RejectCode,
    /// Safe message, at most 256 bytes.
    pub message: String,
    /// Retry hint for `busy` and `shutdown`.
    pub retry_after_ms: Option<u32>,
    /// Supported range for `unsupported_version`.
    pub supported: Option<ProtocolRange>,
    /// Supported codecs for `unsupported_codec`.
    pub codecs: Option<Vec<CodecName>>,
    /// This master for `wrong_master`.
    pub master_id: Option<MasterId>,
}

impl Validate for Reject {
    fn validate(&self) -> Result<(), Error> {
        text("code", &self.code.0, 1, MAX_CAPABILITY)?;
        text("message", &self.message, 0, MAX_REJECT_MESSAGE)?;
        self.codecs
            .as_ref()
            .map_or(Ok(()), |codecs| list("codecs", codecs, 0, MAX_CODECS))
    }
}
