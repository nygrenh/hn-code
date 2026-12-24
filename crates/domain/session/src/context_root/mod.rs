//! What a branch's model requests start reading from.
//!
//! A context root replaces everything before a point of the branch with one text. The turn
//! tree never changes; each turn names the root it began with and the one a follow-up uses.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use id_base::ContextRootId;

/// Whether automatic summaries are held off on a branch.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum AutoHold {
    /// Summaries start at the usual trigger.
    #[default]
    None,
    /// Summaries wait until the input limit is reached, because one was undone.
    UntilFull,
}

/// What a model request on a branch starts from. The default reads the whole branch.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct ContextStart {
    /// The root; `None` reads from the first turn.
    pub root: Option<ContextRootId>,
    /// The hold, which stays with the branch.
    pub hold: AutoHold,
}
