//! Explicit boundary exports: the upstream types in this crate's public signatures.
//!
//! UIs build on these view and intent types and never name protocol DTOs.

pub use client_state::view;
pub use client_state::{
    ClientCache, ClientConfig, ClientRegistry, ConnectionId, MasterState, OutboxStore,
    RegistryRecord,
};
pub use id_base::{DeviceId, MasterId, SessionId};
pub use key_store::KeyStore;
pub use time_base::Timestamp;
