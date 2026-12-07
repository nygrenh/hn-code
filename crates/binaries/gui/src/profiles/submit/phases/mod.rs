//! The submission of the wizard: its phases, their replies and failures.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{Intent, IntentFailure, Mutation, ProfileView, SecretBytes};

use crate::app::App;
use crate::errors::human_failure;
use crate::projects::Tracked;
use crate::wizard::{Effect, PhaseState, Submission};

use super::super::{Editing, ProfileForm, Task};

const OFFLINE: &str = "hn-code is not connected to the master. Reconnect it and retry";

impl Task {
    const fn label(self) -> &'static str {
        match self {
            Self::Create => "Create the profile",
            Self::StoreKey => "Store the API key on the master",
            Self::Save => "Save the changes",
            Self::ReplaceKey => "Replace the API key",
        }
    }
}

impl ProfileForm {
    /// The index of the phase waiting on the master.
    fn running(&self) -> Option<usize> {
        self.flow
            .submission
            .phases()
            .iter()
            .position(|p| p.state == PhaseState::Running)
    }

    /// The task of the phase waiting on the master.
    fn running_task(&self) -> Option<Task> {
        self.running().and_then(|i| self.tasks.get(i).copied())
    }
}

impl App {
    /// Starts the submission of the draft.
    pub(crate) fn profile_submit(&mut self) {
        let Some(form) = &mut self.profiles else {
            return;
        };
        if form.submitting() {
            return;
        }
        let checked = match form.check(&self.model) {
            Ok(checked) => checked,
            Err(why) => {
                form.note = Some(why.into());
                return;
            }
        };
        let key = !form.secret.is_blank();
        let mut tasks = Vec::new();
        match &form.editing {
            Some(editing) => {
                if form.update(editing, checked).is_some() {
                    tasks.push(Task::Save);
                }
                if form.replace_key && key {
                    tasks.push(Task::ReplaceKey);
                }
            }
            None => {
                tasks.push(Task::Create);
                if key {
                    tasks.push(Task::StoreKey);
                }
            }
        }
        if tasks.is_empty() {
            form.note = Some("Nothing changed".into());
            return;
        }
        let labels: Vec<&str> = tasks.iter().map(|t| t.label()).collect();
        form.flow.submission.start(&labels);
        form.tasks = tasks;
        self.profile_send(0);
    }

    /// Runs phase `index` again after a failure.
    pub(crate) fn profile_retry(&mut self, index: usize) {
        self.profile_send(index);
    }

    /// Sends the work of phase `index`; the phase fails when it cannot be sent.
    fn profile_send(&mut self, index: usize) {
        let Some(form) = &self.profiles else { return };
        let Some(task) = form.tasks.get(index).copied() else {
            return;
        };
        if task == Task::Create && form.unsure {
            return self.profile_check(index);
        }
        let Some(form) = &self.profiles else { return };
        let built = match task {
            Task::Create => form.check(&self.model).map(|checked| {
                let master = checked.master;
                let add = Mutation::AddProfile {
                    master,
                    name: checked.name,
                    provider: checked.provider,
                    model: checked.model,
                    base_url: checked.base_url,
                    params: checked.params,
                    secret: None,
                };
                Some((Intent::Mutate(add), Tracked::AddProfile(master)))
            }),
            Task::Save => form.check(&self.model).map(|checked| {
                let master = checked.master;
                form.editing
                    .as_ref()
                    .and_then(|editing| form.update(editing, checked))
                    .map(|edit| (Intent::Mutate(edit), Tracked::UpdateProfile(master)))
            }),
            Task::StoreKey | Task::ReplaceKey => Ok(form.editing.as_ref().map(|editing| {
                let key = form.secret.expose().trim().as_bytes().to_vec();
                let set = Mutation::SetProfileSecret {
                    master: editing.original.id.master(),
                    profile: *editing.original.id.id(),
                    secret: SecretBytes::new(key),
                };
                (
                    Intent::Mutate(set),
                    Tracked::ProfileSecret(editing.original.id.master()),
                )
            })),
        };
        match built {
            Ok(Some((intent, tracked))) => {
                if !self.catalog_submit(intent, tracked) {
                    self.profile_phase_failed(OFFLINE.into());
                }
            }
            Ok(None) => self.profile_phase_done(),
            Err(why) => self.profile_phase_failed(why.into()),
        }
    }

    /// Asks the master for its profiles and waits for them before a retry decides.
    fn profile_check(&mut self, index: usize) {
        self.profile_refresh_offers();
        let master = self.profiles.as_ref().and_then(|f| f.target(&self.model));
        let reading = master.is_some_and(|m| {
            (self.catalog.tracked.values()).any(|t| matches!(t, Tracked::Profiles(id) if *id == m))
        });
        let Some(form) = &mut self.profiles else {
            return;
        };
        if !reading {
            return self.profile_phase_failed(OFFLINE.into());
        }
        form.checking = true;
        if let Submission::Running(phases) = &mut form.flow.submission
            && let Some(phase) = phases.get_mut(index)
        {
            phase.label = "Checking whether it was created…".into();
        }
    }

    /// The profile list answered (or failed) while a retry waited for it.
    pub(crate) fn profile_checked(&mut self, ok: bool) {
        let Some(form) = self.profiles.as_mut().filter(|f| f.checking) else {
            return;
        };
        form.checking = false;
        let Some(index) = form.running() else { return };
        let task = form.tasks.get(index).copied();
        if let (Submission::Running(phases), Some(task)) = (&mut form.flow.submission, task)
            && let Some(phase) = phases.get_mut(index)
        {
            phase.label = task.label().into();
        }
        if !ok {
            let text = "hn-code could not check whether it was created. Retry to check again.";
            return self.profile_phase_failed(text.into());
        }
        if self.profile_adopt() {
            return;
        }
        if let Some(form) = &mut self.profiles {
            form.unsure = false;
        }
        self.profile_send(index);
    }

    fn profile_refresh_offers(&mut self) {
        let master = self.profiles.as_ref().and_then(|f| f.target(&self.model));
        if let Some(master) = master {
            self.refresh_offers(master);
        }
    }

    /// Takes over a profile an unanswered create already made, found by name.
    fn profile_adopt(&mut self) -> bool {
        let Some(form) = &self.profiles else {
            return false;
        };
        let name = form.name.trim();
        let found = form
            .target(&self.model)
            .and_then(|master| self.catalog.offers.get(&master))
            .and_then(|offers| offers.profiles.iter().find(|p| p.name == name))
            .cloned();
        let Some(found) = found else { return false };
        if let Some(form) = &mut self.profiles {
            form.unsure = false;
            form.editing = Some(Editing { original: found });
            form.replace_key = !form.secret.is_blank();
        }
        self.profile_phase_done();
        true
    }

    /// Marks the running phase done and starts the next, if any.
    fn profile_phase_done(&mut self) {
        let Some(form) = &mut self.profiles else {
            return;
        };
        let Some(index) = form.running() else { return };
        form.flow.submission.set(index, PhaseState::Done);
        if let Some(next) = form.running() {
            self.profile_send(next);
        } else {
            drop(form.secret.take());
            form.replace_key = false;
        }
    }

    fn profile_phase_failed(&mut self, text: String) {
        if let Some(form) = &mut self.profiles
            && let Some(index) = form.running()
        {
            form.flow.submission.set(index, PhaseState::Failed(text));
        }
    }

    /// The wizard waits on a reply of `task`.
    fn waiting_for(&self, task: impl Fn(Task) -> bool) -> bool {
        self.profiles
            .as_ref()
            .is_some_and(|f| f.running_task().is_some_and(task))
    }

    /// Lists a profile the master added and goes on to its key.
    pub(crate) fn profile_added(&mut self, master: MasterId, profile: &ProfileView) {
        let profiles = &mut self.catalog.offers.entry(master).or_default().profiles;
        profiles.retain(|known| known.id != profile.id);
        profiles.push(profile.clone());
        if !self.waiting_for(|t| t == Task::Create) {
            return;
        }
        if let Some(form) = &mut self.profiles {
            // From here on the draft edits the created profile, so a retry never adds twice.
            form.editing = Some(Editing {
                original: profile.clone(),
            });
            form.replace_key = !form.secret.is_blank();
            form.unsure = false;
        }
        self.profile_phase_done();
    }

    /// Lists the edited profile and goes on to its key.
    pub(crate) fn profile_updated(&mut self, master: MasterId, profile: &ProfileView) {
        let profiles = &mut self.catalog.offers.entry(master).or_default().profiles;
        match profiles.iter_mut().find(|known| known.id == profile.id) {
            Some(known) => *known = profile.clone(),
            None => profiles.push(profile.clone()),
        }
        if !self.waiting_for(|t| t == Task::Save) {
            return;
        }
        if let Some(form) = &mut self.profiles {
            form.editing = Some(Editing {
                original: profile.clone(),
            });
        }
        self.profile_phase_done();
    }

    /// The master stored the typed key.
    pub(crate) fn profile_key_stored(&mut self, profile: &ProfileView) {
        if !self.waiting_for(|t| matches!(t, Task::StoreKey | Task::ReplaceKey)) {
            return;
        }
        if let Some(form) = &mut self.profiles {
            form.editing = Some(Editing {
                original: profile.clone(),
            });
        }
        self.profile_phase_done();
    }

    /// The failed add or save is shown on its phase; the draft and key stay.
    pub(crate) fn add_failed(&mut self, failure: &IntentFailure) -> bool {
        self.phase_failure(failure)
    }

    /// The failed edit is shown on its phase; the draft and key stay.
    pub(crate) fn update_failed(&mut self, failure: &IntentFailure) -> bool {
        self.phase_failure(failure)
    }

    pub(crate) fn phase_failure(&mut self, failure: &IntentFailure) -> bool {
        let waiting = self
            .profiles
            .as_ref()
            .is_some_and(|f| f.running().is_some());
        if waiting {
            let unsure = matches!(
                failure,
                IntentFailure::Timeout | IntentFailure::ConnectionLost | IntentFailure::Abandoned
            );
            let creating = self
                .profiles
                .as_ref()
                .is_some_and(|f| f.running_task() == Some(Task::Create));
            let mut text = human_failure(failure);
            if unsure && creating {
                text.push_str(" The profile may have been created; retrying checks first.");
                self.profile_refresh_offers();
            }
            if let Some(form) = &mut self.profiles {
                form.unsure = unsure && creating;
            }
            self.profile_phase_failed(text);
        }
        waiting
    }
}
