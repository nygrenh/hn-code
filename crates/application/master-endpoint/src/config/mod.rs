//! Endpoint bounds and deadlines (S3-2 §5.4, §5.6, §8.1; S3-1 §5.2).
use crate::prelude::*;

use std::time::Duration;

use catalog::ProviderKind;

/// The unvalidated values of an [`EndpointConfig`]; [`Self::new`] holds the S3-2 defaults.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EndpointConfigParts {
    /// The display name sent in `Welcome` and `MasterInfo`.
    pub master_name: String,
    /// Endpoints advertised in invites (`ws://host:port`), at most 8.
    pub endpoints: Vec<String>,
    /// Provider kinds listed in `MasterInfo`, each once.
    pub provider_kinds: Vec<ProviderKind>,
    /// Live connections, paired and unpaired.
    pub max_connections: usize,
    /// Live unpaired connections, separate from `max_connections`.
    pub max_unpaired: usize,
    /// Live connections of one device.
    pub max_connections_per_device: usize,
    /// The three Noise messages.
    pub handshake_deadline: Duration,
    /// The smallest idle timeout granted; the protocol floor is `MIN_IDLE_MS`.
    pub min_idle_ms: u32,
    /// From the handshake to `Hello`.
    pub hello_deadline: Duration,
    /// From the handshake to `Paired`.
    pub unpaired_deadline: Duration,
    /// From decode to response enqueue.
    pub request_deadline: Duration,
    /// One transport write.
    pub write_deadline: Duration,
    /// Flushing the writer at close and shutdown.
    pub drain_deadline: Duration,
    /// Requests between decode and response.
    pub max_inflight: usize,
    /// Live subscriptions.
    pub max_subscriptions: usize,
    /// Outbound frames queued per connection.
    pub outbound_frames: usize,
    /// Outbound bytes queued per connection.
    pub outbound_bytes: usize,
    /// Durable frames queued per subscription before a reset.
    pub sub_backlog_frames: usize,
    /// Pairing attempts per peer key and per source address, refilled over `pairing_window`.
    pub pairing_attempts: u32,
    /// The pairing throttle window.
    pub pairing_window: Duration,
    /// `invalid_frame` errors tolerated within `invalid_frame_window`.
    pub invalid_frame_limit: usize,
    /// The window of the `invalid_frame` limit.
    pub invalid_frame_window: Duration,
    /// Staged uploads tracked at once, across every device and session.
    pub max_staged_uploads: usize,
    /// Staged uploads one device may hold at once.
    pub max_staged_per_device: usize,
    /// A staged upload expires this long after its last chunk.
    pub upload_ttl: Duration,
    /// How often expired uploads are swept.
    pub upload_sweep_period: Duration,
}

impl EndpointConfigParts {
    /// The S3-2 defaults with this display name and advertised endpoints.
    pub fn new(master_name: impl Into<String>, endpoints: Vec<String>) -> Self {
        Self {
            master_name: master_name.into(),
            endpoints,
            provider_kinds: Vec::new(),
            max_connections: 64,
            max_unpaired: 8,
            max_connections_per_device: 8,
            handshake_deadline: Duration::from_secs(10),
            min_idle_ms: protocol::MIN_IDLE_MS,
            hello_deadline: Duration::from_secs(10),
            unpaired_deadline: Duration::from_secs(10),
            request_deadline: Duration::from_secs(15),
            write_deadline: Duration::from_secs(10),
            drain_deadline: Duration::from_secs(2),
            max_inflight: 32,
            max_subscriptions: 64,
            outbound_frames: 256,
            outbound_bytes: 4 * 1024 * 1024,
            sub_backlog_frames: 64,
            pairing_attempts: 5,
            pairing_window: Duration::from_secs(60),
            invalid_frame_limit: 8,
            invalid_frame_window: Duration::from_secs(60),
            max_staged_uploads: 256,
            max_staged_per_device: 16,
            upload_ttl: Duration::from_secs(60 * 60),
            upload_sweep_period: Duration::from_secs(10 * 60),
        }
    }
}

/// Validated endpoint configuration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EndpointConfig(EndpointConfigParts);

impl EndpointConfig {
    /// Validates the parts.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Invalid`] naming the field for a zero bound or deadline, a name over
    /// 64 bytes, more than 8 endpoints, an endpoint over 256 bytes or a repeated provider
    /// kind. No side effects.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub fn try_new(parts: EndpointConfigParts) -> Result<Self, Error> {
        let bounds = [
            ("max_connections", parts.max_connections),
            ("max_unpaired", parts.max_unpaired),
            (
                "max_connections_per_device",
                parts.max_connections_per_device,
            ),
            ("max_inflight", parts.max_inflight),
            ("max_subscriptions", parts.max_subscriptions),
            ("outbound_frames", parts.outbound_frames),
            ("outbound_bytes", parts.outbound_bytes),
            ("sub_backlog_frames", parts.sub_backlog_frames),
            ("invalid_frame_limit", parts.invalid_frame_limit),
            ("max_staged_uploads", parts.max_staged_uploads),
            ("max_staged_per_device", parts.max_staged_per_device),
        ];
        if let Some((field, _)) = bounds.iter().find(|(_, value)| *value == 0) {
            return Err(Error::invalid_field(field));
        }
        let deadlines = [
            ("handshake_deadline", parts.handshake_deadline),
            ("hello_deadline", parts.hello_deadline),
            ("unpaired_deadline", parts.unpaired_deadline),
            ("request_deadline", parts.request_deadline),
            ("write_deadline", parts.write_deadline),
            ("drain_deadline", parts.drain_deadline),
            ("pairing_window", parts.pairing_window),
            ("invalid_frame_window", parts.invalid_frame_window),
            ("upload_ttl", parts.upload_ttl),
            ("upload_sweep_period", parts.upload_sweep_period),
        ];
        if let Some((field, _)) = deadlines.iter().find(|(_, value)| value.is_zero()) {
            return Err(Error::invalid_field(field));
        }
        if parts.min_idle_ms == 0 || parts.min_idle_ms > protocol::MAX_IDLE_MS {
            return Err(Error::invalid_field("min_idle_ms"));
        }
        if parts.pairing_attempts == 0 {
            return Err(Error::invalid_field("pairing_attempts"));
        }
        if parts.master_name.len() > protocol::MAX_NAME {
            return Err(Error::invalid_field("master_name"));
        }
        if parts.endpoints.len() > 8 || parts.endpoints.iter().any(|item| item.len() > 256) {
            return Err(Error::invalid_field("endpoints"));
        }
        let kinds = &parts.provider_kinds;
        if kinds
            .iter()
            .enumerate()
            .any(|(index, kind)| kinds.get(..index).is_some_and(|seen| seen.contains(kind)))
        {
            return Err(Error::invalid_field("provider_kinds"));
        }
        if parts.max_inflight > usize::from(u16::MAX)
            || parts.max_subscriptions > usize::from(u16::MAX)
        {
            return Err(Error::invalid_field("max_inflight"));
        }
        Ok(Self(parts))
    }

    /// Returns the validated values.
    pub const fn parts(&self) -> &EndpointConfigParts {
        &self.0
    }
}
