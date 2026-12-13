//! Profile replies advance only the phase and mounted owner that sent them.
use crate::prelude::*;

use client_state::re_exports::ProfileId;
use client_state::view::{
    ClientEvent, IntentAction, IntentFailure, IntentReply, IntentStatus, MutationKind, ProfileView,
    Q, Replayed, Target,
};

use crate::app::{App, FlowResult, Layer, LayerId};
use crate::form::{Failure, Purpose, Submission};

use super::submit::Attempt;
use super::{Picker, ProfileFeedback, ProfileForm, SubmitIssue, Task};

impl Attempt {
    fn matches_action(self, action: &IntentAction, profile: Option<Q<ProfileId>>) -> bool {
        if self.purpose == Purpose::Verify {
            return false;
        }
        let master = self.binding.intent.master();
        match self.phase {
            Task::Create => {
                action.kind == MutationKind::AddProfile && action.target == Target::Profiles(master)
            }
            Task::UpdateFields => {
                action.kind == MutationKind::UpdateProfile
                    && profile.is_some_and(|id| action.target == Target::Profile(id))
            }
            Task::StoreKey | Task::ReplaceKey => {
                action.kind == MutationKind::SetProfileSecret
                    && profile.is_some_and(|id| action.target == Target::Profile(id))
            }
        }
    }

    fn failure(self, failure: IntentFailure) -> Failure<SubmitIssue> {
        let verify = self.phase == Task::Create
            && matches!(
                failure,
                IntentFailure::Timeout
                    | IntentFailure::ConnectionLost
                    | IntentFailure::Abandoned
                    | IntentFailure::MalformedResponse
            );
        if verify {
            Failure::Verify(SubmitIssue::CheckCreate(failure))
        } else {
            Failure::Retry(SubmitIssue::Request(failure))
        }
    }

    fn apply_status(self, submission: &mut Submission<Task, SubmitIssue>, status: &IntentStatus) {
        match status {
            IntentStatus::Queued | IntentStatus::Completed(_) => {}
            IntentStatus::Uncertain => {
                submission.mark_uncertain(&self.phase, self.binding);
            }
            IntentStatus::Failed(failure) => {
                submission.failed(&self.phase, self.binding, self.failure(failure.clone()));
            }
            IntentStatus::Conflict(problem) => {
                submission.failed(
                    &self.phase,
                    self.binding,
                    Failure::Retry(SubmitIssue::Request(IntentFailure::Conflict(
                        problem.clone(),
                    ))),
                );
            }
        }
    }
}

impl App {
    pub(crate) fn profile_event(&mut self, event: &ClientEvent) -> bool {
        if self.local_probe_event(event) {
            return true;
        }
        if self.local_models_event(event) {
            return true;
        }
        let ClientEvent::Intent { id, status, action } = event else {
            return false;
        };
        let attempt = self.layers.iter().rev().find_map(|layer| {
            let Layer::Profiles(form) = layer else {
                return None;
            };
            let attempt = Attempt::current(form.submission.as_ref()?)?;
            (attempt.binding.intent.id() == id
                && self.layers.id_of(layer) == Some(attempt.binding.owner))
            .then_some(attempt)
        });
        if let Some(attempt) = attempt {
            self.finish_profile(attempt, status, action.as_deref());
            return true;
        }
        let Some((owner, picker)) = self.layers.iter().rev().find_map(|layer| {
            let Layer::Profiles(form) = layer else {
                return None;
            };
            let picker = Picker::ALL.into_iter().find(|&picker| {
                form.search(picker)
                    .asked
                    .is_some_and(|asked| asked.id == *id)
            })?;
            Some((self.layers.id_of(layer)?, picker))
        }) else {
            return false;
        };
        match status {
            IntentStatus::Completed(IntentReply::Models(page)) => {
                self.models_reply(owner, picker, *id, page)
            }
            IntentStatus::Completed(_) => {
                self.models_failed(owner, picker, *id, &IntentFailure::MalformedResponse)
            }
            IntentStatus::Failed(failure) => self.models_failed(owner, picker, *id, failure),
            IntentStatus::Conflict(problem) => self.models_failed(
                owner,
                picker,
                *id,
                &IntentFailure::Conflict(problem.clone()),
            ),
            IntentStatus::Uncertain | IntentStatus::Queued => {}
        }
        true
    }

    fn finish_profile(
        &mut self,
        attempt: Attempt,
        status: &IntentStatus,
        action: Option<&IntentAction>,
    ) {
        let owner = attempt.binding.owner;
        let master = attempt.binding.intent.master();
        let Some(Layer::Profiles(form)) = self.layers.layer(owner) else {
            return;
        };
        let existing = form.editing.as_ref().map(|editing| editing.original.id);
        if action.is_some_and(|action| !attempt.matches_action(action, existing)) {
            return;
        }
        let IntentStatus::Completed(reply) = status else {
            if let Some(Layer::Profiles(form)) = self.layers.layer_mut(owner)
                && let Some(submission) = form.submission.as_mut()
            {
                attempt.apply_status(submission, status);
            }
            return;
        };
        match (attempt.purpose, reply) {
            (Purpose::Verify, IntentReply::Profiles { profiles, .. })
                if profiles.iter().all(|profile| profile.id.master() == master) =>
            {
                // Listing exposes current server state. Only the exact keyed
                // create reply can identify which profile this form created.
                self.catalog
                    .offers
                    .entry(master)
                    .or_default()
                    .profiles
                    .clone_from(profiles);
                if let Some(Layer::Profiles(form)) = self.layers.layer_mut(owner)
                    && let Some(submission) = form.submission.as_mut()
                    && submission.verified_for_retry(&attempt.phase, attempt.binding)
                {
                    self.profile_send(owner);
                }
            }
            (Purpose::Mutate, IntentReply::Profile(profile, replayed)) => {
                if profile.id.master() != master || existing.is_some_and(|id| id != profile.id) {
                    return;
                }
                let valid = match attempt.phase {
                    Task::Create => {
                        *replayed == Replayed::Yes || matches_fields(form, &self.model, profile)
                    }
                    Task::UpdateFields => form.editing.as_ref().is_some_and(|editing| {
                        profile.revision > editing.original.revision
                            && profile.provider.kind() == editing.original.provider.kind()
                            && (*replayed == Replayed::Yes
                                || matches_fields(form, &self.model, profile))
                    }),
                    Task::StoreKey | Task::ReplaceKey => {
                        form.editing.as_ref().is_some_and(|editing| {
                            profile.revision > editing.original.revision
                                && profile.provider.kind() == editing.original.provider.kind()
                                && profile.has_secret
                        })
                    }
                };
                if valid {
                    self.commit_profile(attempt, profile);
                } else {
                    self.fail_profile(attempt, attempt.failure(IntentFailure::MalformedResponse));
                }
            }
            (Purpose::Verify, IntentReply::Profiles { .. }) => {}
            _ => self.fail_profile(
                attempt,
                if attempt.phase == Task::Create {
                    Failure::Verify(SubmitIssue::UnexpectedReply)
                } else {
                    Failure::Retry(SubmitIssue::UnexpectedReply)
                },
            ),
        }
    }

    fn fail_profile(&mut self, attempt: Attempt, failure: Failure<SubmitIssue>) {
        if let Some(Layer::Profiles(form)) = self.layers.layer_mut(attempt.binding.owner)
            && let Some(submission) = form.submission.as_mut()
        {
            submission.failed(&attempt.phase, attempt.binding, failure);
        }
    }

    fn commit_profile(&mut self, attempt: Attempt, profile: &ProfileView) {
        let owner = attempt.binding.owner;
        let parent = self.layers.parent_of(owner);
        let Some(Layer::Profiles(form)) = self.layers.layer_mut(owner) else {
            return;
        };
        let Some(submission) = form.submission.as_mut() else {
            return;
        };
        if !submission.committed(&attempt.phase, attempt.binding) {
            return;
        }
        let complete = submission.current().is_none();
        let local_server = form.local_server;
        form.phase_key = None;
        form.acknowledge(profile);
        let created = form
            .wizard
            .then_some(FlowResult::ProfileCreated(profile.id));
        let key_saved = matches!(attempt.phase, Task::StoreKey | Task::ReplaceKey);
        if key_saved {
            drop(form.secret.take());
            form.show_key = false;
            form.replace_key = false;
        }
        let key_only = form.key_only;
        let hold_for_local_check = complete && local_server && form.wizard;
        if hold_for_local_check {
            form.local_saved_profile = Some(profile.clone());
            form.submission = None;
        }
        self.update_listed_profile(profile);
        if complete {
            if hold_for_local_check {
                let _ = self.check_local_models(owner, profile.id.master(), *profile.id.id());
                let _ = self.refresh_offers(profile.id.master());
                return;
            }
            if self.complete_form(owner, created)
                && key_only
                && let Some(parent) = parent
                && let Some(Layer::Profiles(form)) = self.layers.layer_mut(parent)
            {
                form.note = Some(ProfileFeedback::KeyReplaced(profile.name.clone()));
            }
            let _ = self.refresh_offers(profile.id.master());
        } else {
            self.profile_send(owner);
        }
    }

    pub(crate) fn profile_runtime_stopped(&mut self) {
        let owners: Vec<LayerId> = self
            .layers
            .iter()
            .filter_map(|layer| {
                if matches!(layer, Layer::Profiles(_)) {
                    self.layers.id_of(layer)
                } else {
                    None
                }
            })
            .collect();
        for owner in owners {
            let Some(Layer::Profiles(form)) = self.layers.layer_mut(owner) else {
                continue;
            };
            if let Some(submission) = form.submission.as_mut()
                && let Some(attempt) = Attempt::current(submission)
            {
                submission.failed(
                    &attempt.phase,
                    attempt.binding,
                    attempt.failure(IntentFailure::ConnectionLost),
                );
            }
            for picker in Picker::ALL {
                let search = form.search_mut(picker);
                search.due = None;
                if search.asked.take().is_some() {
                    search.failed = Some(IntentFailure::ConnectionLost);
                }
            }
        }
    }

    fn update_listed_profile(&mut self, profile: &ProfileView) {
        let profiles = &mut self
            .catalog
            .offers
            .entry(profile.id.master())
            .or_default()
            .profiles;
        match profiles.iter_mut().find(|row| row.id == profile.id) {
            Some(known) => *known = profile.clone(),
            None => profiles.push(profile.clone()),
        }
    }
}

fn matches_fields(form: &ProfileForm, model: &crate::model::Model, profile: &ProfileView) -> bool {
    form.check(model).is_ok_and(|draft| {
        draft.name == profile.name
            && draft.model == profile.model
            && draft.provider == profile.provider
            && draft.base_url == profile.base_url
            && draft.params == profile.params
    })
}
