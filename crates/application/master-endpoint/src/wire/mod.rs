//! The only server-side conversions between protocol DTOs and domain types.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

pub(crate) mod errors;
pub(crate) mod events;
pub(crate) mod inbound;
pub(crate) mod outbound;
