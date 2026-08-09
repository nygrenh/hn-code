//! Small, dependency-neutral types shared by Tau's raw transports.
//!
//! This crate deliberately does not re-export Tokio, tungstenite, or futures.
//! Transport users deal in [`RawMessage`] and the validated [`TransportConfig`]
//! rather than depending on the implementation facade.
#![forbid(unsafe_code)]

/// The maximum message size accepted by the raw transports.
pub const MAX_MESSAGE_SIZE: usize = 1 << 20;

/// An opaque transport payload.
///
/// The byte-buffer implementation remains private to the transport facade so
/// callers do not need to depend on `bytes`.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct RawMessage(bytes::Bytes);

impl RawMessage {
    /// Copies an opaque payload into a transport message.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self(bytes::Bytes::copy_from_slice(bytes))
    }

    /// Creates an opaque payload from owned bytes.
    pub fn from_vec(bytes: Vec<u8>) -> Self {
        Self(bytes::Bytes::from(bytes))
    }

    /// Borrows the payload bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Consumes the message and returns owned bytes.
    pub fn into_vec(self) -> Vec<u8> {
        self.0.to_vec()
    }

    /// Returns the payload length.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns whether the payload is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl AsRef<[u8]> for RawMessage {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl From<Vec<u8>> for RawMessage {
    fn from(bytes: Vec<u8>) -> Self {
        Self::from_vec(bytes)
    }
}

error_base::define_error!(
    ConfigError,
    ConfigErrorKind,
    transport_config_err {
        InvalidMaxMessageSize { requested: usize }
    }
);

/// Validated limits shared by client and server WebSocket connections.
///
/// The default is one MiB. A smaller limit may be selected for a particular
/// endpoint, but zero and values above [`MAX_MESSAGE_SIZE`] are rejected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TransportConfig {
    max_message_size: usize,
}

impl TransportConfig {
    /// Creates a configuration with the requested maximum message size.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigErrorKind::InvalidMaxMessageSize`] when `max_message_size`
    /// is zero or exceeds [`MAX_MESSAGE_SIZE`].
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

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests {
    use super::{ConfigErrorKind, MAX_MESSAGE_SIZE, RawMessage, TransportConfig};

    #[test]
    fn raw_message_has_an_opaque_owned_boundary() {
        let message = RawMessage::from_bytes(b"tau");
        assert_eq!(message.as_bytes(), b"tau");
        assert_eq!(message.len(), 3);
        assert!(!message.is_empty());
        assert_eq!(message.into_vec(), b"tau");
    }

    #[test]
    fn default_config_is_bounded_to_one_mib() {
        assert_eq!(
            TransportConfig::default().max_message_size(),
            MAX_MESSAGE_SIZE
        );
        assert_eq!(MAX_MESSAGE_SIZE, 1_048_576);
    }

    #[test]
    fn config_rejects_zero_and_values_above_the_bound() {
        assert!(matches!(
            TransportConfig::new(0).unwrap_err().kind(),
            ConfigErrorKind::InvalidMaxMessageSize { requested: 0 }
        ));
        assert!(matches!(
            TransportConfig::new(MAX_MESSAGE_SIZE + 1)
                .unwrap_err()
                .kind(),
            ConfigErrorKind::InvalidMaxMessageSize { .. }
        ));
        assert_eq!(
            TransportConfig::new(1024)
                .expect("valid limit")
                .max_message_size(),
            1024
        );
    }
}
