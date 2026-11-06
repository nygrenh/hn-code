use crate::prelude::*;

use std::fmt;

use crypto_base::zeroize::Zeroize;

use crate::fingerprint::static_key_fingerprint;

/// Length of an X25519 Noise static key.
pub const STATIC_KEY_LEN: usize = 32;

/// A Noise static public key (X25519).
///
/// Public keys are not secret, so `Debug` prints them as hex.
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub struct StaticPublicKey([u8; STATIC_KEY_LEN]);

impl StaticPublicKey {
    /// Wraps raw key bytes. Any 32 bytes are a syntactically valid X25519 key.
    pub const fn from_bytes(bytes: [u8; STATIC_KEY_LEN]) -> Self {
        Self(bytes)
    }

    /// Borrows the raw key bytes.
    pub const fn as_bytes(&self) -> &[u8; STATIC_KEY_LEN] {
        &self.0
    }

    /// Returns the raw fingerprint for `domain`; see [`static_key_fingerprint`].
    pub fn fingerprint(&self, domain: FingerprintDomain) -> [u8; crate::FINGERPRINT_LEN] {
        static_key_fingerprint(domain, self)
    }
}

impl From<[u8; STATIC_KEY_LEN]> for StaticPublicKey {
    fn from(bytes: [u8; STATIC_KEY_LEN]) -> Self {
        Self(bytes)
    }
}

impl TryFrom<&[u8]> for StaticPublicKey {
    type Error = Error;

    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidKeyLength`] unless `bytes` has 32 bytes.
    fn try_from(bytes: &[u8]) -> Result<Self, Error> {
        <[u8; STATIC_KEY_LEN]>::try_from(bytes)
            .map(Self)
            .map_err(|error| {
                crypto_err!(
                    InvalidKeyLength {
                        expected: STATIC_KEY_LEN,
                        actual: bytes.len()
                    },
                    "noise static key must contain 32 bytes",
                    error
                )
            })
    }
}

impl AsRef<[u8]> for StaticPublicKey {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for StaticPublicKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("StaticPublicKey(")?;
        for byte in self.0 {
            write!(formatter, "{byte:02x}")?;
        }
        formatter.write_str(")")
    }
}

/// Private key bytes, zeroized on drop.
#[derive(Clone)]
struct PrivateKeyBytes([u8; STATIC_KEY_LEN]);

impl Drop for PrivateKeyBytes {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

/// A validated Noise static keypair whose public key matches its private key.
///
/// The private key is zeroized on drop and never printed by `Debug`.
/// Equality compares public keys, which determine the private key here.
#[derive(Clone)]
pub struct NoiseKeyPair {
    private: PrivateKeyBytes,
    public: StaticPublicKey,
}

impl fmt::Debug for NoiseKeyPair {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NoiseKeyPair")
            .field("public", &self.public)
            .finish_non_exhaustive()
    }
}

impl PartialEq for NoiseKeyPair {
    fn eq(&self, other: &Self) -> bool {
        self.public == other.public
    }
}

impl Eq for NoiseKeyPair {}

impl NoiseKeyPair {
    /// Validates and constructs a keypair from stored key material.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidKeyLength`] when either key is not 32
    /// bytes, [`ErrorKind::KeyMismatch`] when `public` does not belong to
    /// `private`, or [`ErrorKind::InvalidConfiguration`] when the built-in
    /// Noise suite cannot be initialized. `private` is zeroized on every path.
    ///
    /// # Panics
    ///
    /// Does not panic for arbitrary input.
    pub fn new(mut private: Vec<u8>, public: Vec<u8>) -> Result<Self, Error> {
        let result = Self::from_parts(&private, &public);
        private.zeroize();
        result
    }

    fn from_parts(private: &[u8], public: &[u8]) -> Result<Self, Error> {
        let public = StaticPublicKey::try_from(public)?;
        let keypair = Self::from_private_slice(private)?;
        if keypair.public != public {
            return Err(crypto_err!(
                KeyMismatch,
                "noise static public key does not match the private key"
            ));
        }
        Ok(keypair)
    }

    fn from_private_slice(private: &[u8]) -> Result<Self, Error> {
        if private.len() != STATIC_KEY_LEN {
            return Err(crypto_err!(
                InvalidKeyLength {
                    expected: STATIC_KEY_LEN,
                    actual: private.len()
                },
                "noise static key must contain 32 bytes"
            ));
        }
        let mut bytes = PrivateKeyBytes([0; STATIC_KEY_LEN]);
        bytes.0.copy_from_slice(private);
        let public = derive_public_key(&bytes.0)?;
        Ok(Self {
            private: bytes,
            public,
        })
    }

    /// Borrows the private key bytes; valid only while `self` is alive.
    pub fn private_key(&self) -> &[u8; STATIC_KEY_LEN] {
        &self.private.0
    }

    /// Returns the public key.
    pub fn public_key(&self) -> &StaticPublicKey {
        &self.public
    }
}

pub(crate) fn derive_public_key(private: &[u8; STATIC_KEY_LEN]) -> Result<StaticPublicKey, Error> {
    use crypto_base::snow::resolvers::{CryptoResolver, DefaultResolver};

    let params = noise_params()?;
    let mut dh = DefaultResolver.resolve_dh(&params.dh).ok_or_else(|| {
        crypto_err!(
            InvalidConfiguration,
            "built-in noise suite has no key agreement implementation"
        )
    })?;
    dh.set(private);
    StaticPublicKey::try_from(dh.pubkey())
}

fn noise_params() -> Result<crypto_base::snow::params::NoiseParams, Error> {
    NOISE_PROTOCOL.parse().map_err(|error| {
        crypto_err!(
            InvalidConfiguration,
            "invalid built-in noise protocol",
            error
        )
    })
}

/// Generates a new random Noise static keypair from the OS entropy source.
///
/// # Errors
///
/// Returns [`ErrorKind::KeyGeneration`] when the backend cannot obtain
/// entropy and [`ErrorKind::InvalidConfiguration`] when the built-in suite
/// cannot be initialized. No partial keypair is returned.
///
/// # Panics
///
/// Does not panic for entropy or backend failures.
pub fn generate_noise_keypair() -> Result<NoiseKeyPair, Error> {
    let mut generated = crypto_base::snow::Builder::new(noise_params()?)
        .generate_keypair()
        .map_err(|error| crypto_err!(KeyGeneration, "failed to generate noise keypair", error))?;
    let result = NoiseKeyPair::from_parts(&generated.private, &generated.public);
    generated.private.zeroize();
    result
}
