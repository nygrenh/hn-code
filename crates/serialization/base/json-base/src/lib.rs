//! Narrow JSON dependency surface for the JSON-defined Tau wire contract.
//!
//! `RawValue` is re-exported through `serde_json` for protocol DTOs that must
//! preserve unknown event data exactly. This crate does not define protocol
//! validation or error categories; those belong to the protocol and codec
//! crates.

#![forbid(unsafe_code)]

pub use serde_json;

pub mod prelude {
    pub use serde_base::{Deserialize, Serialize};
    pub use serde_json::{Value, from_slice, to_vec};
}

pub mod re_exports {
    pub use serde_base::serde;
    pub use serde_base::{Deserialize, Serialize};
    pub use serde_json;
}
