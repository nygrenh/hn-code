//! Narrow JSON dependency surface for the JSON-defined hn-code wire contract.
//!
//! `RawValue` is re-exported through `serde_json` for protocol DTOs that must
//! preserve unknown event data exactly. This crate does not define protocol
//! validation or error categories; those belong to the protocol and codec
//! crates.

#![forbid(unsafe_code)]

pub use cut::string_start;

/// The small JSON surface used by hn-code's protocol and provider adapters.
pub mod serde_json {
    pub use ::serde_json::{Error, Value, from_slice, from_str, from_value, to_string, to_vec};

    pub mod value {
        pub use ::serde_json::value::RawValue;
    }
}

mod cut;

pub mod prelude;

pub mod re_exports;
