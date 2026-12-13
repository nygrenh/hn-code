//! Explicit conversions between GUI workspace state and its stored DTOs.
use crate::prelude::*;

use std::collections::HashSet;

use client_state::re_exports::{ProjectId, SessionId};
use client_state::view::Q;

use crate::dock::Pane;
use crate::onboarding::Step;
use crate::persist::{
    ComposerDraft, LocalRecoveryId, RecoveredMessage, SetupProgress, WorkspaceState,
};

use super::{
    StoredDraft, StoredProject, StoredRecoveredMessage, StoredSession, StoredSetupProgress,
    StoredStep, StoredWorkspace,
};

impl From<Q<SessionId>> for StoredSession {
    fn from(value: Q<SessionId>) -> Self {
        Self {
            master: value.master(),
            session: *value.id(),
        }
    }
}

impl From<&StoredSession> for Q<SessionId> {
    fn from(value: &StoredSession) -> Self {
        Self::new(value.master, value.session)
    }
}

impl From<Q<ProjectId>> for StoredProject {
    fn from(value: Q<ProjectId>) -> Self {
        Self {
            master: value.master(),
            project: *value.id(),
        }
    }
}

impl From<&StoredProject> for Q<ProjectId> {
    fn from(value: &StoredProject) -> Self {
        Self::new(value.master, value.project)
    }
}

impl From<Step> for StoredStep {
    fn from(value: Step) -> Self {
        match value {
            Step::Master => Self::Master,
            Step::Device => Self::Device,
            Step::Model => Self::Model,
            Step::Project => Self::Project,
            Step::Session => Self::Session,
        }
    }
}

impl From<StoredStep> for Step {
    fn from(value: StoredStep) -> Self {
        match value {
            StoredStep::Master => Self::Master,
            StoredStep::Device => Self::Device,
            StoredStep::Model => Self::Model,
            StoredStep::Project => Self::Project,
            StoredStep::Session => Self::Session,
        }
    }
}

impl TryFrom<&WorkspaceState> for StoredWorkspace {
    type Error = Error;

    fn try_from(value: &WorkspaceState) -> Result<Self, Self::Error> {
        validate(value)?;
        Ok(Self {
            active_session: value.active_session.map(StoredSession::from),
            collapsed_projects: value
                .collapsed_projects
                .iter()
                .copied()
                .map(StoredProject::from)
                .collect(),
            active_pane: value.active_pane.map(Pane::index),
            composer_drafts: value
                .composer_drafts
                .iter()
                .map(|draft| StoredDraft {
                    session: StoredSession::from(draft.session),
                    text: draft.text.clone(),
                })
                .collect(),
            recovered_messages: value
                .recovered_messages
                .iter()
                .map(|message| StoredRecoveredMessage {
                    id: message.id.get(),
                    session: StoredSession::from(message.session),
                    text: message.text.clone(),
                })
                .collect(),
            next_recovery_id: value.next_recovery_id.map(LocalRecoveryId::get),
            selected_setup_master: value.selected_setup_master,
            setup: value
                .setup
                .iter()
                .map(|progress| StoredSetupProgress {
                    master: progress.master,
                    skipped: progress
                        .skipped
                        .iter()
                        .copied()
                        .map(StoredStep::from)
                        .collect(),
                    completed: progress.completed,
                    device_name_pending: progress.device_name_pending,
                })
                .collect(),
            checklist_dismissed: value.checklist_dismissed,
        })
    }
}

impl TryFrom<&StoredWorkspace> for WorkspaceState {
    type Error = Error;

    fn try_from(value: &StoredWorkspace) -> Result<Self, Self::Error> {
        let active_pane = match value.active_pane {
            Some(index) => Some(Pane::from_index(index).ok_or_else(|| {
                gui_err!(LocalState, "stored workspace names an unknown active pane")
            })?),
            None => None,
        };
        let workspace = Self {
            active_session: value.active_session.as_ref().map(Q::from),
            collapsed_projects: value.collapsed_projects.iter().map(Q::from).collect(),
            active_pane,
            composer_drafts: value
                .composer_drafts
                .iter()
                .map(|draft| ComposerDraft {
                    session: Q::from(&draft.session),
                    text: draft.text.clone(),
                })
                .collect(),
            recovered_messages: value
                .recovered_messages
                .iter()
                .map(|message| {
                    Ok(RecoveredMessage {
                        id: LocalRecoveryId::new(message.id)?,
                        session: Q::from(&message.session),
                        text: message.text.clone(),
                    })
                })
                .collect::<Result<_, Error>>()?,
            next_recovery_id: value
                .next_recovery_id
                .map(LocalRecoveryId::new)
                .transpose()?,
            selected_setup_master: value.selected_setup_master,
            setup: value
                .setup
                .iter()
                .map(|progress| SetupProgress {
                    master: progress.master,
                    skipped: progress.skipped.iter().copied().map(Step::from).collect(),
                    completed: progress.completed,
                    device_name_pending: progress.device_name_pending,
                })
                .collect(),
            checklist_dismissed: value.checklist_dismissed,
        };
        validate(&workspace)?;
        Ok(workspace)
    }
}

fn validate(workspace: &WorkspaceState) -> Result<(), Error> {
    let mut projects = HashSet::new();
    if workspace
        .collapsed_projects
        .iter()
        .any(|project| !projects.insert(*project))
    {
        return Err(gui_err!(
            LocalState,
            "workspace has duplicate collapsed projects"
        ));
    }
    let mut drafts = HashSet::new();
    if workspace
        .composer_drafts
        .iter()
        .any(|draft| !drafts.insert(draft.session))
    {
        return Err(gui_err!(
            LocalState,
            "workspace has duplicate composer drafts"
        ));
    }
    let mut recovery_ids = HashSet::new();
    let mut maximum = 0;
    for message in &workspace.recovered_messages {
        if !recovery_ids.insert(message.id) {
            return Err(gui_err!(LocalState, "workspace has duplicate recovery ids"));
        }
        maximum = maximum.max(message.id.get());
    }
    if workspace
        .next_recovery_id
        .is_some_and(|next| next.get() <= maximum)
    {
        return Err(gui_err!(
            LocalState,
            "workspace recovery id sequence is invalid"
        ));
    }
    let mut setup_masters = HashSet::new();
    for progress in &workspace.setup {
        if !setup_masters.insert(progress.master) {
            return Err(gui_err!(
                LocalState,
                "workspace has duplicate setup masters"
            ));
        }
        let mut steps = HashSet::new();
        if progress
            .skipped
            .iter()
            .any(|step| !steps.insert(StoredStep::from(*step)))
        {
            return Err(gui_err!(LocalState, "workspace has duplicate setup steps"));
        }
    }
    Ok(())
}
