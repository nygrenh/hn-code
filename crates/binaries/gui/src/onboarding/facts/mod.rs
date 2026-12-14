//! Facts and readiness for one selected master.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::view::{Fetch, Remote, RemoteSource, SessionListView};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Step {
    Master,
    Device,
    Model,
    Project,
    Session,
}

impl Step {
    pub(super) const ALL: [Self; 5] = [
        Self::Master,
        Self::Device,
        Self::Model,
        Self::Project,
        Self::Session,
    ];
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Status {
    Done,
    Todo,
    Offline,
    Loading,
    Failed,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Facts {
    pub(super) selected: bool,
    pub(super) connected: bool,
    pub(super) device_known: bool,
    pub(super) profiles: Remote<usize>,
    pub(super) projects: Remote<usize>,
    pub(super) sessions: Remote<usize>,
}

fn status(remote: &Remote<usize>) -> Status {
    match (&remote.fetch, remote.source, remote.value) {
        (Fetch::Failed(_), _, _) => Status::Failed,
        (Fetch::Idle, RemoteSource::Live, Some(0)) => Status::Todo,
        (Fetch::Idle, RemoteSource::Live, Some(_)) => Status::Done,
        _ => Status::Loading,
    }
}

impl Facts {
    pub(super) fn completed_record(selected: bool) -> Self {
        Self {
            selected,
            connected: true,
            device_known: true,
            profiles: Remote {
                value: Some(1),
                source: RemoteSource::Live,
                fetch: Fetch::Idle,
            },
            projects: Remote {
                value: Some(1),
                source: RemoteSource::Live,
                fetch: Fetch::Idle,
            },
            sessions: Remote {
                value: Some(1),
                source: RemoteSource::Live,
                fetch: Fetch::Idle,
            },
        }
    }

    pub(super) fn from_resources(
        connected: bool,
        device_known: bool,
        profiles: Remote<usize>,
        list: Remote<Arc<SessionListView>>,
    ) -> Self {
        let projects = list
            .value
            .as_ref()
            .map(|value| value.projects.iter().filter(|row| !row.archived).count());
        let sessions = list
            .value
            .as_ref()
            .map(|value| value.sessions.iter().filter(|row| !row.archived).count());
        let source = if list.value.as_ref().is_some_and(|value| value.loaded) {
            list.source
        } else {
            RemoteSource::Cache
        };
        Self {
            selected: true,
            connected,
            device_known,
            profiles,
            projects: Remote {
                value: projects,
                source,
                fetch: list.fetch.clone(),
            },
            sessions: Remote {
                value: sessions,
                source,
                fetch: list.fetch,
            },
        }
    }

    pub(crate) fn status(&self, step: Step) -> Status {
        match step {
            Step::Master if self.connected => Status::Done,
            Step::Master if !self.selected => Status::Todo,
            _ if !self.connected => Status::Offline,
            Step::Device if !self.device_known => Status::Loading,
            Step::Device => Status::Done,
            Step::Model => status(&self.profiles),
            Step::Project => status(&self.projects),
            Step::Session => status(&self.sessions),
            Step::Master => Status::Offline,
        }
    }

    pub(super) fn can_open(&self, step: Step) -> bool {
        match step {
            Step::Master => true,
            Step::Device => self.connected && self.device_known,
            Step::Model | Step::Project => self.connected,
            Step::Session => {
                self.status(Step::Model) == Status::Done
                    && self.status(Step::Project) == Status::Done
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SetupState {
    NoMaster,
    Incomplete,
    Complete,
}

pub(super) fn setup_state(facts: &Facts) -> Option<SetupState> {
    if !facts.selected {
        return Some(SetupState::NoMaster);
    }
    let statuses = Step::ALL.map(|step| facts.status(step));
    if statuses.iter().all(|status| *status == Status::Done) {
        Some(SetupState::Complete)
    } else if statuses
        .iter()
        .all(|status| matches!(status, Status::Todo | Status::Done))
    {
        Some(SetupState::Incomplete)
    } else {
        None
    }
}

/// Whether a step is still to do and was not skipped.
pub(super) fn unsettled(facts: &Facts, skipped: impl Fn(Step) -> bool) -> bool {
    match setup_state(facts) {
        Some(SetupState::NoMaster) => true,
        Some(SetupState::Incomplete) => Step::ALL
            .iter()
            .any(|step| facts.status(*step) == Status::Todo && !skipped(*step)),
        Some(SetupState::Complete) | None => false,
    }
}

#[cfg(test)]
mod tests;
