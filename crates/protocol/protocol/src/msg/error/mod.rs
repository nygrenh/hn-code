//! The RPC `Error` kind (0x00FF) with typed detail (S3-2 §7.1).
//!
//! Durable outcomes (S3-2 §7.2) are never RPC errors; they travel in events
//! and `WorkItemSummary.state.outcome`.
use crate::prelude::*;

use serde::{Deserialize, Serialize};

use crate::types::OpenEnum;
use crate::validate::{BoundReason, bound, text};

pub use codes::{
    BusyScope, ErrorCode, InvalidFrameReason, InvalidRequestReason, LimitKind, NotFoundEntity,
    SubscriptionErrorReason, TimeoutOp, UnauthorizedReason, UnavailableWhat,
};
pub use precondition::PreconditionCurrent;

use precondition::unit;

mod codes;
mod precondition;

/// Most bytes of an error message.
pub const MAX_ERROR_MESSAGE: usize = 512;
const MAX_ERROR_FIELD: usize = 64;

/// Body of `Error` (0x00FF). `detail.tag` always equals `code`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireError {
    /// Error code.
    pub code: ErrorCode,
    /// Safe message: lowercase, no trailing punctuation, no secrets or provider text.
    pub message: String,
    /// Retry hint.
    pub retry_after_ms: Option<u32>,
    /// Detail payload, see [`ErrorDetail`].
    pub detail: OpenEnum,
}

impl WireError {
    /// Builds an error whose code and detail come from `detail`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Bound`] for an unsafe message or malformed detail,
    /// or [`ErrorKind::Encode`] when the detail cannot be encoded.
    pub fn new(
        detail: &ErrorDetail,
        message: impl Into<String>,
        retry_after_ms: Option<u32>,
    ) -> Result<Self, Error> {
        detail.validate()?;
        let detail = detail.to_open()?;
        let message = message.into();
        validate_message(&message)?;
        Ok(Self {
            code: ErrorCode::new(detail.tag),
            message,
            retry_after_ms,
            detail,
        })
    }

    /// The typed detail; `Ok(None)` for an unknown code.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidBody`] when a known code has a malformed detail.
    pub fn detail(&self) -> Result<Option<ErrorDetail>, Error> {
        ErrorDetail::from_open(&self.detail)
    }
}

impl Validate for WireError {
    fn validate(&self) -> Result<(), Error> {
        validate_message(&self.message)?;
        if self.detail.tag != self.code.get() {
            return Err(bound("detail", BoundReason::Malformed));
        }
        self.detail.validate()?;
        match ErrorDetail::from_open(&self.detail) {
            Ok(Some(detail)) => detail.validate(),
            Ok(None) => Ok(()),
            Err(_error) => Err(bound("detail", BoundReason::Malformed)),
        }
    }
}

fn validate_message(message: &str) -> Result<(), Error> {
    text("message", message, 0, MAX_ERROR_MESSAGE)?;
    if message
        .chars()
        .any(|character| character.is_uppercase() || character.is_control())
        || message.chars().next().is_some_and(char::is_whitespace)
        || message
            .chars()
            .last()
            .is_some_and(|character| character.is_whitespace() || character.is_ascii_punctuation())
    {
        return Err(bound("message", BoundReason::Malformed));
    }
    Ok(())
}

/// Typed `Error.detail`, one variant per [`ErrorCode`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ErrorDetail {
    /// A bound or shape check failed.
    InvalidRequest {
        /// Field name, at most 64 bytes.
        field: String,
        /// Why.
        reason: InvalidRequestReason,
    },
    /// The frame body could not be read; the connection stays open.
    InvalidFrame {
        /// Why.
        reason: InvalidFrameReason,
    },
    /// Unknown or ungranted kind.
    UnsupportedMessage {
        /// The kind.
        kind: Kind,
    },
    /// The connection is unpaired.
    PairingRequired,
    /// Not allowed.
    Unauthorized {
        /// Why.
        reason: UnauthorizedReason,
    },
    /// The target does not exist.
    NotFound {
        /// What was missing.
        entity: NotFoundEntity,
    },
    /// The request raced a change; see [`PreconditionCurrent`].
    PreconditionFailed {
        /// Current state.
        current: OpenEnum,
    },
    /// The idempotency key was used for another command.
    IdempotencyConflict {
        /// Kind of the original request.
        original_kind: Kind,
    },
    /// A resource limit was hit.
    ResourceLimit {
        /// Which limit.
        limit: LimitKind,
        /// The limit value.
        max: u64,
    },
    /// Try again later (`retry_after_ms`).
    Busy {
        /// What is busy.
        scope: BusyScope,
    },
    /// Not available now.
    Unavailable {
        /// What is unavailable.
        what: UnavailableWhat,
    },
    /// A subscription could not be served.
    SubscriptionError {
        /// Why.
        reason: SubscriptionErrorReason,
    },
    /// Cancelled by `CancelRequest`.
    Cancelled,
    /// The server request deadline expired; the outcome is unknown.
    Timeout {
        /// What timed out.
        op: TimeoutOp,
    },
    /// A bug; never used for classifiable failures.
    Internal {
        /// Log correlation id.
        incident: u64,
    },
}

impl ErrorDetail {
    fn validate(&self) -> Result<(), Error> {
        match self {
            Self::InvalidRequest { field, .. } => text("detail.field", field, 0, MAX_ERROR_FIELD),
            Self::PreconditionFailed { current } => match PreconditionCurrent::from_open(current) {
                Ok(Some(current)) => current.validate(),
                Ok(None) => Ok(()),
                Err(_error) => Err(bound("detail.current", BoundReason::Malformed)),
            },
            _ => Ok(()),
        }
    }

    /// The error code of this detail.
    pub const fn code(&self) -> ErrorCode {
        match self {
            Self::InvalidRequest { .. } => ErrorCode::INVALID_REQUEST,
            Self::InvalidFrame { .. } => ErrorCode::INVALID_FRAME,
            Self::UnsupportedMessage { .. } => ErrorCode::UNSUPPORTED_MESSAGE,
            Self::PairingRequired => ErrorCode::PAIRING_REQUIRED,
            Self::Unauthorized { .. } => ErrorCode::UNAUTHORIZED,
            Self::NotFound { .. } => ErrorCode::NOT_FOUND,
            Self::PreconditionFailed { .. } => ErrorCode::PRECONDITION_FAILED,
            Self::IdempotencyConflict { .. } => ErrorCode::IDEMPOTENCY_CONFLICT,
            Self::ResourceLimit { .. } => ErrorCode::RESOURCE_LIMIT,
            Self::Busy { .. } => ErrorCode::BUSY,
            Self::Unavailable { .. } => ErrorCode::UNAVAILABLE,
            Self::SubscriptionError { .. } => ErrorCode::SUBSCRIPTION_ERROR,
            Self::Cancelled => ErrorCode::CANCELLED,
            Self::Timeout { .. } => ErrorCode::TIMEOUT,
            Self::Internal { .. } => ErrorCode::INTERNAL,
        }
    }

    /// Encodes as an `OpenEnum` tagged with [`ErrorDetail::code`].
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Bound`] for a `field` over 64 bytes and
    /// [`ErrorKind::Encode`] when postcard fails.
    pub fn to_open(&self) -> Result<OpenEnum, Error> {
        let tag = self.code().get();
        match self {
            Self::InvalidRequest { field, reason } => {
                text("detail.field", field, 0, MAX_ERROR_FIELD)?;
                OpenEnum::pack(tag, &(field, reason))
            }
            Self::InvalidFrame { reason } => OpenEnum::pack(tag, reason),
            Self::UnsupportedMessage { kind } => OpenEnum::pack(tag, kind),
            Self::PairingRequired | Self::Cancelled => OpenEnum::pack(tag, &()),
            Self::Unauthorized { reason } => OpenEnum::pack(tag, reason),
            Self::NotFound { entity } => OpenEnum::pack(tag, entity),
            Self::PreconditionFailed { current } => OpenEnum::pack(tag, current),
            Self::IdempotencyConflict { original_kind } => OpenEnum::pack(tag, original_kind),
            Self::ResourceLimit { limit, max } => OpenEnum::pack(tag, &(limit, max)),
            Self::Busy { scope } => OpenEnum::pack(tag, scope),
            Self::Unavailable { what } => OpenEnum::pack(tag, what),
            Self::SubscriptionError { reason } => OpenEnum::pack(tag, reason),
            Self::Timeout { op } => OpenEnum::pack(tag, op),
            Self::Internal { incident } => OpenEnum::pack(tag, incident),
        }
    }

    /// Decodes an `OpenEnum`; `Ok(None)` for an unknown tag.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidBody`] when a known tag has a malformed body.
    pub fn from_open(open: &OpenEnum) -> Result<Option<Self>, Error> {
        Ok(Some(match ErrorCode::new(open.tag) {
            ErrorCode::INVALID_REQUEST => {
                let (field, reason) = open.unpack()?;
                Self::InvalidRequest { field, reason }
            }
            ErrorCode::INVALID_FRAME => Self::InvalidFrame {
                reason: open.unpack()?,
            },
            ErrorCode::UNSUPPORTED_MESSAGE => Self::UnsupportedMessage {
                kind: open.unpack()?,
            },
            ErrorCode::PAIRING_REQUIRED => unit(open, Self::PairingRequired)?,
            ErrorCode::UNAUTHORIZED => Self::Unauthorized {
                reason: open.unpack()?,
            },
            ErrorCode::NOT_FOUND => Self::NotFound {
                entity: open.unpack()?,
            },
            ErrorCode::PRECONDITION_FAILED => Self::PreconditionFailed {
                current: open.unpack()?,
            },
            ErrorCode::IDEMPOTENCY_CONFLICT => Self::IdempotencyConflict {
                original_kind: open.unpack()?,
            },
            ErrorCode::RESOURCE_LIMIT => {
                let (limit, max) = open.unpack()?;
                Self::ResourceLimit { limit, max }
            }
            ErrorCode::BUSY => Self::Busy {
                scope: open.unpack()?,
            },
            ErrorCode::UNAVAILABLE => Self::Unavailable {
                what: open.unpack()?,
            },
            ErrorCode::SUBSCRIPTION_ERROR => Self::SubscriptionError {
                reason: open.unpack()?,
            },
            ErrorCode::CANCELLED => unit(open, Self::Cancelled)?,
            ErrorCode::TIMEOUT => Self::Timeout { op: open.unpack()? },
            ErrorCode::INTERNAL => Self::Internal {
                incident: open.unpack()?,
            },
            _ => return Ok(None),
        }))
    }
}

wire_body! {
    WireError => ERROR,
}
