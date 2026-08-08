#![forbid(unsafe_code)]

#[cfg(test)]
mod tests;

error_base::define_error!(
    Error,
    ErrorKind,
    crypto_err {
        InvalidConfiguration,
        KeyGeneration
    }
);

/// The Noise pattern used by Tau's secure channel.
pub const NOISE_PROTOCOL: &str = "Noise_XX_25519_ChaChaPoly_SHA256";

/// A Noise static keypair. Persistence and device pairing are intentionally
/// outside this crate; callers must supply a persisted key when stable peer
/// identity is required.
#[derive(Clone, Eq, PartialEq)]
pub struct NoiseKeyPair {
    private: Vec<u8>,
    public: Vec<u8>,
}

impl std::fmt::Debug for NoiseKeyPair {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NoiseKeyPair")
            .field("public", &self.public)
            .finish_non_exhaustive()
    }
}

impl Drop for NoiseKeyPair {
    fn drop(&mut self) {
        use crypto_base::zeroize::Zeroize;

        self.private.zeroize();
    }
}

impl NoiseKeyPair {
    pub fn new(mut private: Vec<u8>, public: Vec<u8>) -> Result<Self, Error> {
        if private.len() != 32 || public.len() != 32 {
            use crypto_base::zeroize::Zeroize;

            private.zeroize();
            return Err(crypto_err!(
                InvalidConfiguration,
                "Noise static keys must contain 32-byte private and public keys",
            ));
        }

        let derived_public = match derive_public_key(&private) {
            Ok(public) => public,
            Err(error) => {
                use crypto_base::zeroize::Zeroize;

                private.zeroize();
                return Err(error);
            }
        };
        if derived_public != public {
            use crypto_base::zeroize::Zeroize;

            private.zeroize();
            return Err(crypto_err!(
                InvalidConfiguration,
                "Noise static public key does not match the private key",
            ));
        }

        Ok(Self { private, public })
    }

    pub fn private_key(&self) -> &[u8] {
        &self.private
    }

    pub fn public_key(&self) -> &[u8] {
        &self.public
    }
}

fn derive_public_key(private: &[u8]) -> Result<Vec<u8>, Error> {
    use crypto_base::snow::resolvers::{CryptoResolver, DefaultResolver};

    let params: crypto_base::snow::params::NoiseParams =
        NOISE_PROTOCOL.parse().map_err(|error| {
            crypto_err!(
                InvalidConfiguration,
                "invalid built-in Noise protocol",
                error,
            )
        })?;
    let resolver = DefaultResolver;
    let mut dh = resolver.resolve_dh(&params.dh).ok_or_else(|| {
        crypto_err!(
            InvalidConfiguration,
            "built-in Noise protocol has no key agreement implementation",
        )
    })?;
    dh.set(private);
    Ok(dh.pubkey().to_vec())
}

pub fn generate_noise_keypair() -> Result<NoiseKeyPair, Error> {
    let params = NOISE_PROTOCOL.parse().map_err(|error| {
        crypto_err!(
            InvalidConfiguration,
            "invalid built-in Noise protocol",
            error,
        )
    })?;
    let builder = crypto_base::snow::Builder::new(params);
    let keypair = builder
        .generate_keypair()
        .map_err(|error| crypto_err!(KeyGeneration, "failed to generate Noise keypair", error,))?;
    NoiseKeyPair::new(keypair.private, keypair.public)
}

pub mod prelude {
    pub use crate::{Error, ErrorKind, NOISE_PROTOCOL, NoiseKeyPair};
}

pub mod re_exports {}

/// The reviewed Noise implementation used by `secure-channel`. Higher-level
/// crates should use `secure-channel` rather than constructing Noise states.
pub use crypto_base::snow;
