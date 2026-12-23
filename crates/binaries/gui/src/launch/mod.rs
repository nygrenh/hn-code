//! The ordered writes that end in a new session, each retried with its own key.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::LaunchStep;
use client_state::re_exports::{IdempotencyKey, MasterId, ProfileId, ProjectId, SessionId};
use client_state::view::{
    ContextWindow, Intent, IntentFailure, IntentId, IntentReply, IntentStatus, Mutation,
    OpenRouterView, ProfileParams, ProviderKind, ProviderView, Q, SecretBytes, SessionDefaults,
    SessionPolicyChoice,
};

use crate::connection::SecretText;

pub(crate) use view::status;

mod drive;
mod run;
#[cfg(test)]
mod tests;
mod view;

/// Which screen runs a launch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Owner {
    Setup,
    NewSession,
    /// A session started from a project row without a screen.
    Direct,
}

/// A model profile to create first.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NewProfile {
    pub(crate) name: String,
    pub(crate) kind: ProviderKind,
    pub(crate) model: String,
    pub(crate) base_url: Option<String>,
    pub(crate) context: Option<ContextWindow>,
    /// Kept until the master stored it; `Debug` redacts it.
    pub(crate) secret: SecretText,
}

/// The project a session starts in.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Project {
    Known(Q<ProjectId>),
    /// A folder to register first.
    Folder {
        name: String,
        path: String,
    },
}

/// What the session starts with, beyond the saved defaults.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Model {
    /// The saved default model.
    Saved,
    /// Another profile, for this session only.
    Profile(ProfileId),
}

/// What a launch does.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Spec {
    pub(crate) profile: Option<NewProfile>,
    pub(crate) project: Project,
    pub(crate) model: Model,
}

/// What a reply did to the launch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Progress {
    /// Not this launch's reply, or still waiting.
    Waiting,
    /// Send the next step.
    Next,
    /// The session exists.
    Done(Q<SessionId>),
    /// The step failed; sending again retries it.
    Failed,
}

/// A running launch: the steps, how far it got, and what it learned.
#[derive(Debug)]
pub(crate) struct Launch {
    master: MasterId,
    spec: Spec,
    steps: Vec<LaunchStep>,
    at: usize,
    pub(crate) asked: Option<IntentId>,
    /// The key of the step in flight; a retry sends the same one.
    key: Option<IdempotencyKey>,
    profile: Option<ProfileId>,
    project: Option<Q<ProjectId>>,
    defaults: Option<SessionDefaults>,
    pub(crate) failure: Option<IntentFailure>,
}

impl Launch {
    pub(crate) fn new(master: MasterId, spec: Spec) -> Self {
        let mut steps = Vec::new();
        if spec.profile.is_some() {
            steps.push(LaunchStep::Profile);
        }
        if matches!(spec.project, Project::Folder { .. }) {
            steps.push(LaunchStep::Project);
        }
        if spec.profile.is_some() {
            steps.push(LaunchStep::Defaults);
        }
        steps.push(LaunchStep::Session);
        Self {
            master,
            spec,
            steps,
            at: 0,
            asked: None,
            key: None,
            profile: None,
            project: None,
            defaults: None,
            failure: None,
        }
    }

    /// The step in flight or waiting to be sent.
    pub(crate) fn step(&self) -> Option<LaunchStep> {
        self.steps.get(self.at).copied()
    }

    /// Whether the launch waits for a reply.
    pub(crate) const fn busy(&self) -> bool {
        self.asked.is_some()
    }

    /// Whether `status` of `id` belongs to the step in flight, and what it changed.
    pub(crate) fn apply(&mut self, id: IntentId, status: &IntentStatus) -> Progress {
        if self.asked != Some(id) {
            return Progress::Waiting;
        }
        let reply = match status {
            IntentStatus::Queued | IntentStatus::Uncertain => return Progress::Waiting,
            IntentStatus::Completed(reply) => reply,
            IntentStatus::Failed(failure) => return self.fail(failure.clone()),
            IntentStatus::Conflict(problem) => {
                return self.fail(IntentFailure::Conflict(problem.clone()));
            }
        };
        self.asked = None;
        let accepted = match (self.step(), reply) {
            (Some(LaunchStep::Profile), IntentReply::Profile(profile, _))
                if profile.id.master() == self.master =>
            {
                self.profile = Some(*profile.id.id());
                true
            }
            (Some(LaunchStep::Project), IntentReply::Project(project, _))
                if project.id.master() == self.master =>
            {
                self.project = Some(project.id);
                true
            }
            (Some(LaunchStep::Defaults), IntentReply::SessionDefaults(defaults)) => {
                // The read answers first; its reply is patched and sent back.
                if self.defaults.is_none() {
                    self.defaults = Some(*defaults);
                    return Progress::Next;
                }
                true
            }
            (Some(LaunchStep::Session), IntentReply::Session(row, _)) => {
                self.at += 1;
                self.key = None;
                return Progress::Done(row.id);
            }
            _ => false,
        };
        if !accepted {
            return self.fail(IntentFailure::MalformedResponse);
        }
        self.at += 1;
        self.key = None;
        Progress::Next
    }

    fn fail(&mut self, failure: IntentFailure) -> Progress {
        self.asked = None;
        self.failure = Some(failure);
        Progress::Failed
    }
}
