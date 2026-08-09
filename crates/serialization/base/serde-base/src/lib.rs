//! Narrow Serde dependency surface for Tau wire DTO crates.
//!
//! Direct Serde errors belong to the adapter that invokes them. They are not
//! Tau protocol errors and may contain format-specific diagnostics. The
//! explicit JSON codec owns the untrusted-frame validation contract.

#![forbid(unsafe_code)]

pub use serde;
pub use serde::de::DeserializeOwned;
pub use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub mod prelude;

pub mod re_exports;
