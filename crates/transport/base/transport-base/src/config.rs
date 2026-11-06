#![allow(
    unused_imports,
    reason = "convention prelude import; this file needs none"
)]
use crate::prelude::*;
/// The maximum transport message: one secure-channel data frame.
///
/// Equals the secure-channel `MAX_DATA_FRAME_SIZE` (3-byte header plus the
/// 65 536-byte Noise message). That crate owns the number; this one cannot
/// depend on it and only mirrors the value.
pub const MAX_MESSAGE_SIZE: usize = 65_539;

error_base::define_error!(
    ConfigError,
    ConfigErrorKind,
    transport_config_err {
        InvalidMaxMessageSize { requested: usize }
    }
);

/// Validated per-connection limits.
///
/// The default is [`MAX_MESSAGE_SIZE`]. A smaller limit may be selected, but
/// zero and values above [`MAX_MESSAGE_SIZE`] are rejected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TransportConfig {
    max_message_size: usize,
}

impl TransportConfig {
    /// Creates a configuration with the requested maximum message size.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigErrorKind::InvalidMaxMessageSize`] when
    /// `max_message_size` is zero or exceeds [`MAX_MESSAGE_SIZE`].
    pub fn new(max_message_size: usize) -> Result<Self, ConfigError> {
        if max_message_size == 0 || max_message_size > MAX_MESSAGE_SIZE {
            return Err(transport_config_err!(
                InvalidMaxMessageSize {
                    requested: max_message_size
                },
                "transport message size is outside the supported range",
            ));
        }
        Ok(Self { max_message_size })
    }

    /// Returns the maximum number of bytes in one transport message.
    pub const fn max_message_size(self) -> usize {
        self.max_message_size
    }
}

impl Default for TransportConfig {
    fn default() -> Self {
        Self {
            max_message_size: MAX_MESSAGE_SIZE,
        }
    }
}

impl TryFrom<usize> for TransportConfig {
    type Error = ConfigError;

    fn try_from(max_message_size: usize) -> Result<Self, Self::Error> {
        Self::new(max_message_size)
    }
}
