//! The saved session defaults: view them, change them.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{MasterId, ProfileId};
use client_state::view::{IntentFailure, IntentId, Mode, Permission};

pub(crate) use view::{Props, body, view};

mod props;
mod update;
mod view;

#[derive(Clone, Debug)]
pub(crate) enum DefaultsMsg {
    Open,
    Mode(Mode),
    Edit(Permission),
    Commands(Permission),
    Model(ProfileId),
    Retry,
}

/// The defaults screen's state; the values themselves live on the master.
#[derive(Debug)]
pub(crate) struct Defaults {
    pub(crate) master: MasterId,
    /// The save in flight.
    pub(crate) saving: Option<IntentId>,
    pub(crate) failure: Option<IntentFailure>,
    /// The change that failed, for a retry.
    last: Option<DefaultsMsg>,
}

impl Defaults {
    pub(crate) const fn new(master: MasterId) -> Self {
        Self {
            master,
            saving: None,
            failure: None,
            last: None,
        }
    }
}
