use crate::prelude::*;

use std::fmt;

use crypto::FINGERPRINT_LEN;

/// Client (initiator) configuration.
///
/// A client always knows which master it targets (from an invite or its
/// registry), so the pinned master key and `MasterId` are mandatory.
#[derive(Clone)]
pub struct ClientConfig {
    device_key: NoiseKeyPair,
    pinned_master_key: StaticPublicKey,
    prologue: ChannelPrologue,
}

impl ClientConfig {
    /// Creates a configuration from this client's per-master device key, the
    /// pinned master static key and the `MasterId` bytes to bind in the prologue.
    ///
    /// `master_id` is not checked against `pinned_master_key`; a master whose
    /// prologue differs fails the handshake with [`ErrorKind::PrologueMismatch`].
    pub fn new(
        device_key: NoiseKeyPair,
        pinned_master_key: StaticPublicKey,
        master_id: [u8; FINGERPRINT_LEN],
    ) -> Self {
        Self {
            device_key,
            pinned_master_key,
            prologue: ChannelPrologue::for_master_id(master_id),
        }
    }

    /// Returns the local device keypair.
    pub fn device_key(&self) -> &NoiseKeyPair {
        &self.device_key
    }

    /// Returns the pinned master static key.
    pub fn pinned_master_key(&self) -> &StaticPublicKey {
        &self.pinned_master_key
    }

    /// Returns the prologue this client binds.
    pub fn prologue(&self) -> &ChannelPrologue {
        &self.prologue
    }
}

impl fmt::Debug for ClientConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientConfig")
            .field("device_key", &self.device_key)
            .field("pinned_master_key", &self.pinned_master_key)
            .field("prologue", &self.prologue)
            .finish()
    }
}

/// Server (master, responder) configuration.
///
/// The prologue is derived from the master's own static key. Device
/// authorization happens after the handshake against the device registry;
/// [`ServerConfig::pin_client_key`] is an optional stricter check.
#[derive(Clone)]
pub struct ServerConfig {
    master_key: NoiseKeyPair,
    pinned_client_key: Option<StaticPublicKey>,
    prologue: ChannelPrologue,
}

impl ServerConfig {
    /// Creates a configuration from the master's Noise static keypair.
    pub fn new(master_key: NoiseKeyPair) -> Self {
        let prologue = ChannelPrologue::for_master_key(master_key.public_key());
        Self {
            master_key,
            pinned_client_key: None,
            prologue,
        }
    }

    /// Requires the initiator to present exactly `key`.
    pub fn pin_client_key(mut self, key: StaticPublicKey) -> Self {
        self.pinned_client_key = Some(key);
        self
    }

    /// Returns the master keypair.
    pub fn master_key(&self) -> &NoiseKeyPair {
        &self.master_key
    }

    /// Returns the optional pinned client key.
    pub fn pinned_client_key(&self) -> Option<&StaticPublicKey> {
        self.pinned_client_key.as_ref()
    }

    /// Returns the prologue this master binds.
    pub fn prologue(&self) -> &ChannelPrologue {
        &self.prologue
    }
}

impl fmt::Debug for ServerConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ServerConfig")
            .field("master_key", &self.master_key)
            .field("pinned_client_key", &self.pinned_client_key)
            .field("prologue", &self.prologue)
            .finish()
    }
}
