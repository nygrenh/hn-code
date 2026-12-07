#![forbid(unsafe_code)]

/// The small set of Noise types used by hn-code's security crates.
///
/// The upstream `snow` crate is intentionally not exposed wholesale. This
/// module is an internal compatibility facade for the reviewed Noise pattern;
/// higher-level callers should use `secure-channel` instead.
pub mod snow {
    pub use ::snow::{Builder, Error, HandshakeState, StatelessTransportState};

    pub mod params {
        pub use ::snow::params::NoiseParams;
    }

    pub mod resolvers {
        pub use ::snow::resolvers::{CryptoResolver, DefaultResolver};
    }
}

/// The zeroization operation needed by hn-code's private-key owner.
pub mod zeroize {
    pub use ::zeroize::Zeroize;
}

/// Curated primitives for crypto-base consumers.
pub mod prelude;

/// Explicit compatibility exports for the reviewed crypto facade.
pub mod re_exports;
