//! The payloads that change what later requests of a branch start reading from.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use id_base::{ContextRootId, TurnId};

bounded_text!(
    /// What a user asked a summary to pay attention to: 1 to 2048 bytes.
    SummaryFocus,
    "focus",
    1,
    2048
);

/// A user's choice of what follow-ups of a turn start from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SelectContextRoot {
    /// The turn; it must still be the active leaf.
    pub turn: TurnId,
    /// The root; `None` reads the whole branch.
    pub root: Option<ContextRootId>,
}
