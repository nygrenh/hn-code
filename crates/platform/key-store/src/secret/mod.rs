use crate::prelude::*;

use std::fmt;

use crypto::NoiseKeyPair;
use zeroize::Zeroizing;

/// Largest provider API key accepted, in bytes.
pub const MAX_PROVIDER_SECRET_LEN: usize = 8192;

/// A provider API key on its way into the store.
///
/// It has no accessor, no `Clone` and no `Serialize`: the only thing a holder
/// can do is hand it to [`KeyStore::put_provider_key`]. Bytes are zeroized on
/// drop and `Debug` is redacted.
pub struct WriteOnlySecret {
    bytes: Zeroizing<Vec<u8>>,
}

impl WriteOnlySecret {
    /// Wraps provider-key bytes.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidData`] when `bytes` is empty or longer than
    /// [`MAX_PROVIDER_SECRET_LEN`]; the input is zeroized either way.
    pub fn new(bytes: Vec<u8>) -> Result<Self, Error> {
        let bytes = Zeroizing::new(bytes);
        validate_provider_len(bytes.len())?;
        Ok(Self { bytes })
    }

    pub(crate) fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl fmt::Debug for WriteOnlySecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("WriteOnlySecret(<redacted>)")
    }
}

/// A provider API key read back by the master to call the provider.
///
/// Never send it over the wire. Bytes are zeroized on drop, `Debug` is
/// redacted, and there is no `Clone`, `Display` or `Serialize`.
pub struct ProviderSecret {
    bytes: Zeroizing<Vec<u8>>,
}

impl ProviderSecret {
    pub(crate) fn from_stored(bytes: Zeroizing<Vec<u8>>) -> Result<Self, Error> {
        validate_provider_len(bytes.len())?;
        Ok(Self { bytes })
    }

    /// Borrows the secret bytes for a provider request.
    #[must_use]
    pub fn expose(&self) -> &[u8] {
        &self.bytes
    }
}

impl fmt::Debug for ProviderSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ProviderSecret(<redacted>)")
    }
}

fn validate_provider_len(len: usize) -> Result<(), Error> {
    if len == 0 || len > MAX_PROVIDER_SECRET_LEN {
        return Err(key_store_err!(
            InvalidData,
            "provider secret length is out of range"
        ));
    }
    Ok(())
}

/// A client's credential for one master: its own device keypair (one per
/// master) and the pinned master static public key.
///
/// `Debug` shows only public keys; the private key is zeroized on drop by
/// [`NoiseKeyPair`].
#[derive(Clone, Eq, PartialEq)]
pub struct DeviceCredential {
    device: NoiseKeyPair,
    master_static_key: [u8; 32],
}

impl DeviceCredential {
    /// Pairs an existing device keypair with a pinned master key.
    #[must_use]
    pub fn new(device: NoiseKeyPair, master_static_key: [u8; 32]) -> Self {
        Self {
            device,
            master_static_key,
        }
    }

    /// Generates a fresh device keypair for the master with `master_static_key`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Crypto`] when key generation fails.
    pub fn generate(master_static_key: [u8; 32]) -> Result<Self, Error> {
        let device = crypto::generate_noise_keypair().map_err(|error| {
            key_store_err!(Crypto, "failed to generate a device keypair", error)
        })?;
        Ok(Self::new(device, master_static_key))
    }

    /// The device's Noise static keypair for this master.
    #[must_use]
    pub fn device_keypair(&self) -> &NoiseKeyPair {
        &self.device
    }

    /// The pinned master Noise static public key.
    #[must_use]
    pub fn master_static_key(&self) -> &[u8; 32] {
        &self.master_static_key
    }
}

impl fmt::Debug for DeviceCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DeviceCredential")
            .field("device_public", &self.device.public_key())
            .field("master_static_key", &self.master_static_key)
            .finish_non_exhaustive()
    }
}
