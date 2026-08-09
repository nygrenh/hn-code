#![forbid(unsafe_code)]

//! Shared storage error vocabulary and boundary types.
//!
//! Concrete adapters own their SQL schemas and database implementation
//! details; this crate deliberately does not re-export SQLx or persistence
//! rows.

error_base::define_error!(Error, ErrorKind, storage_err { Internal });

pub mod prelude {
    pub use crate::{Error, ErrorKind};
}
