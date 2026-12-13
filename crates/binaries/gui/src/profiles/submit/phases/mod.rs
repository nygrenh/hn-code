//! Starts a mounted profile's ordered submission and dispatches its current phase.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::IdempotencyKey;
use client_state::view::{Intent, IntentFailure, Mutation, Q, ReadRequest, SecretBytes};

use iced::Task as UiTask;

use crate::app::{App, Layer, LayerId, Message};
use crate::form::{Binding, PhaseFailure, PhaseState, Purpose, Recovery, Submission};

use super::super::{ProfileFeedback, ProfileForm, Task, ValidationIssue};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum SubmitIssue {
    Invalid(ValidationIssue),
    MissingConnection,
    Request(IntentFailure),
    CheckCreate(IntentFailure),
    Unlisted,
    UnexpectedReply,
}

impl SubmitIssue {
    pub(crate) fn wording(&self) -> client_present::Wording {
        use client_present::Wording;

        match self {
            Self::Invalid(issue) => Wording::label(issue.text()),
            Self::MissingConnection => Wording::label("Connect to the master before saving"),
            Self::Request(failure) => client_present::failure(failure, None),
            Self::CheckCreate(failure) => {
                PhaseFailure::Request(failure.clone(), Recovery::VerifyProfile).wording()
            }
            Self::Unlisted => Wording::label("That profile is no longer listed")
                .with_detail("Refresh the profile list"),
            Self::UnexpectedReply => {
                Wording::label("The master returned an unexpected profile reply")
            }
        }
    }
}

impl Task {
    pub(in crate::profiles) const fn label(self) -> &'static str {
        match self {
            Self::Create => "Create profile",
            Self::StoreKey => "Store API key",
            Self::UpdateFields => "Save profile fields",
            Self::ReplaceKey => "Replace API key",
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::profiles) struct Attempt {
    pub(in crate::profiles) phase: Task,
    pub(in crate::profiles) purpose: Purpose,
    pub(in crate::profiles) binding: Binding,
}

impl Attempt {
    pub(in crate::profiles) fn current(submission: &Submission<Task, SubmitIssue>) -> Option<Self> {
        let (&phase, state) = submission.current()?;
        match *state {
            PhaseState::Waiting { purpose, binding }
            | PhaseState::Uncertain { purpose, binding } => Some(Self {
                phase,
                purpose,
                binding,
            }),
            PhaseState::Pending
            | PhaseState::Preparing(_)
            | PhaseState::Failed(_)
            | PhaseState::Committed => None,
        }
    }
}

impl ProfileForm {
    pub(crate) fn submitting_request(&self) -> bool {
        self.submission
            .as_ref()
            .and_then(Attempt::current)
            .is_some()
    }

    fn intent(
        &mut self,
        phase: Task,
        purpose: Purpose,
        model: &crate::model::Model,
    ) -> Result<Intent, SubmitIssue> {
        let master = self
            .target(model)
            .ok_or(SubmitIssue::Invalid(ValidationIssue::Master))?;
        if purpose == Purpose::Verify {
            return Ok(Intent::Read(ReadRequest::ListProfiles(master)));
        }
        let mutation = match phase {
            Task::Create => {
                let checked = self.check(model).map_err(SubmitIssue::Invalid)?;
                Mutation::AddProfile {
                    master,
                    name: checked.name,
                    provider: checked.provider,
                    model: checked.model,
                    base_url: checked.base_url,
                    params: checked.params,
                    secret: None,
                }
            }
            Task::UpdateFields => {
                let checked = self.check(model).map_err(SubmitIssue::Invalid)?;
                self.editing
                    .as_ref()
                    .and_then(|editing| self.update(editing, checked))
                    .ok_or(SubmitIssue::UnexpectedReply)?
            }
            Task::StoreKey | Task::ReplaceKey => {
                let editing = self.editing.as_ref().ok_or(SubmitIssue::UnexpectedReply)?;
                let key = self.secret.expose().trim().as_bytes();
                if key.is_empty() {
                    return Err(SubmitIssue::Invalid(
                        ValidationIssue::ReplacementKeyRequired,
                    ));
                }
                Mutation::SetProfileSecret {
                    master,
                    profile: *editing.original.id.id(),
                    secret: SecretBytes::new(key.to_vec()),
                }
            }
        };
        // The submission freezes edits. The same phase therefore reconstructs
        // the same payload from the draft and acknowledged revision.
        let key = match self.phase_key {
            Some(key) => key,
            None => {
                let key = IdempotencyKey::random().map_err(|error| {
                    tracing::warn!(%error, "could not generate a submission key");
                    SubmitIssue::Request(IntentFailure::EntropyUnavailable)
                })?;
                self.phase_key = Some(key);
                key
            }
        };
        Ok(Intent::MutateKeyed { mutation, key })
    }
}

impl App {
    #[cfg(test)]
    pub(crate) fn profile_submit(&mut self) {
        if let Some(owner) = self.layers.profile_owner() {
            drop(self.save_profile(owner));
        }
    }

    pub(in crate::profiles) fn save_profile(&mut self, owner: LayerId) -> UiTask<Message> {
        let Some(Layer::Profiles(form)) = self.layers.layer(owner) else {
            return UiTask::none();
        };
        if !form.wizard && !form.editing_form() {
            return UiTask::none();
        }
        if form.local_saved_profile.is_some() {
            return UiTask::none();
        }
        if form.submission.is_some() {
            self.profile_send(owner);
            return UiTask::none();
        }
        let result = if let Some(issue) = self.validation_issue(form) {
            Err(issue)
        } else if form.key_only {
            Ok(vec![Task::ReplaceKey])
        } else {
            form.check(&self.model).map(|checked| {
                let key = !form.secret.is_blank();
                match &form.editing {
                    Some(editing) => Self::update_phases(form, editing, checked, key),
                    None => {
                        let mut phases = vec![Task::Create];
                        if key {
                            phases.push(Task::StoreKey);
                        }
                        phases
                    }
                }
            })
        };
        let master = form.target(&self.model);
        let Some(Layer::Profiles(form)) = self.layers.layer_mut(owner) else {
            return UiTask::none();
        };
        match result {
            Err(issue) => {
                form.flow.attempt();
                form.note = Some(ProfileFeedback::Invalid(issue));
                if form.editing_form() {
                    return super::super::view::focus_invalid(issue);
                }
            }
            Ok(phases) if phases.is_empty() => {
                form.note = Some(ProfileFeedback::NoChanges);
            }
            Ok(phases) => {
                if form.master.is_none() {
                    form.master = master;
                    let mut baseline = form.draft.baseline().clone();
                    baseline.master = master;
                    form.draft.acknowledge(baseline);
                }
                form.note = None;
                form.show_key = false;
                form.submission = Some(Submission::new(owner, phases));
                self.profile_send(owner);
            }
        }
        UiTask::none()
    }

    fn update_phases(
        form: &ProfileForm,
        editing: &super::super::Editing,
        checked: super::Checked,
        key: bool,
    ) -> Vec<Task> {
        let mut phases = Vec::new();
        if form.update(editing, checked).is_some() {
            phases.push(Task::UpdateFields);
        }
        if form.replace_key && key {
            phases.push(Task::ReplaceKey);
        }
        phases
    }

    pub(in crate::profiles) fn profile_send(&mut self, owner: LayerId) {
        let Some(Layer::Profiles(form)) = self.layers.layer_mut(owner) else {
            return;
        };
        let Some(submission) = form.submission.as_mut() else {
            return;
        };
        let Some((&phase, _)) = submission.current() else {
            return;
        };
        let Some(purpose) = submission.begin(&phase) else {
            return;
        };
        let master = form.target(&self.model);
        let built = form.intent(phase, purpose, &self.model);
        let known = form.editing.as_ref().is_none_or(|editing| {
            self.catalog
                .offers
                .get(&editing.original.id.master())
                .is_some_and(|offers| {
                    offers
                        .profiles
                        .iter()
                        .any(|row| row.id == editing.original.id)
                })
        });
        let sent = match (master, built) {
            (_, Ok(_)) if !known => Err(SubmitIssue::Unlisted),
            (Some(master), Ok(intent)) if self.profile_master_ready(Some(master)) => self
                .submit_id(intent)
                .map(|id| Binding {
                    owner,
                    intent: Q::new(master, id),
                })
                .ok_or(SubmitIssue::MissingConnection),
            (_, Ok(_)) => Err(SubmitIssue::MissingConnection),
            (_, Err(issue)) => Err(issue),
        };
        if let Some(Layer::Profiles(form)) = self.layers.layer_mut(owner)
            && let Some(submission) = form.submission.as_mut()
        {
            match sent {
                Ok(binding) => {
                    submission.bind(&phase, binding);
                }
                Err(issue) => {
                    submission.dispatch_failed(&phase, issue);
                }
            }
        }
    }
}
