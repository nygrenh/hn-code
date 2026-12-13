//! Setup checklist and selected-master progress.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::persist::{SetupProgress, WorkspaceState};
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
    completed: Vec<MasterId>,
}

impl Onboarding {
    pub(crate) fn restore_workspace(&mut self, workspace: &WorkspaceState) {
        self.dismissed = workspace.checklist_dismissed;
        self.selected = workspace.selected_setup_master;
        self.skipped = workspace
            .setup
            .iter()
            .flat_map(|progress| {
                progress
                    .skipped
                    .iter()
                    .copied()
                    .map(move |step| (Some(progress.master), step))
            })
            .collect();
        self.completed = workspace
            .setup
            .iter()
            .filter(|progress| progress.completed)
            .map(|progress| progress.master)
            .collect();
        self.pending_names = workspace
            .setup
            .iter()
            .filter(|progress| progress.device_name_pending)
            .map(|progress| progress.master)
            .collect();
    }

    pub(crate) fn save_workspace(&self, workspace: &mut WorkspaceState) {
        workspace.selected_setup_master = self.selected;
        workspace.checklist_dismissed = self.dismissed;
        let mut masters = self.completed.clone();
        masters.extend(self.pending_names.iter().copied());
        masters.extend(self.skipped.iter().filter_map(|(master, _)| *master));
        masters.sort_unstable();
        masters.dedup();
        workspace.setup = masters
            .into_iter()
            .map(|master| SetupProgress {
                master,
                skipped: self
                    .skipped
                    .iter()
                    .filter_map(|(owner, step)| (*owner == Some(master)).then_some(*step))
                    .collect(),
                completed: self.completed.contains(&master),
                device_name_pending: self.pending_names.contains(&master),
            })
            .collect();
    }
}
