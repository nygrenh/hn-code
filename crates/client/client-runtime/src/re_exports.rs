//! Explicit boundary exports: the upstream types in this crate's public signatures.
//!
//! UIs build on these view and intent types and never name protocol DTOs.

pub use client_state::view;
pub use client_state::{ClientConfig, ConnectionId};
pub use id_base::{MasterId, SessionId};
pub use key_store::KeyStore;
