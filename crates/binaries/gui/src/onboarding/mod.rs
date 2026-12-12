//! Setup checklist and selected-master progress.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::MasterId;

use crate::app::LayerId;

pub(crate) use facts::Step;
pub(crate) use view::view;

mod facts;
mod route;
mod state;
mod update;
mod view;

#[derive(Clone, Debug)]
pub(crate) enum OnbMsg {
    OpenChecklist,
    CloseChecklist(LayerId),
    Select(LayerId, MasterId),
    Open(LayerId, Step),
    Skip(LayerId, Step),
    Retry(LayerId, Step),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Onboarding {
    pub(crate) enabled: bool,
    pub(crate) dismissed: bool,
    selected: Option<MasterId>,
    pending_names: Vec<MasterId>,
    skipped: Vec<(Option<MasterId>, Step)>,
}
