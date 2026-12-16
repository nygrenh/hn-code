//! The settings mutation, replayed exactly when its outcome is ambiguous.
use crate::prelude::*;

use std::fmt;

use client_state::re_exports::{IdempotencyKey, MasterId, ProfileId, RuleId, SessionId};
use client_state::view::{
    AllowRule, ApprovalTimeoutChange, Intent, Mode, Mutation, ProfileChange, Q, Target,
};

use crate::app::App;
use crate::form::{Binding, PhaseFailure, Purpose, Recovery, Submission};
use crate::projects::ProfileChoice;

use super::Wizard;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Job {
    Policy,
}

impl Job {
    pub(super) const fn label(self) -> &'static str {
        "Save the settings"
    }
}

pub(super) struct FrozenRequest {
    mutation: Change,
    key: IdempotencyKey,
}

impl fmt::Debug for FrozenRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FrozenRequest")
            .field("target", &self.target())
            .finish_non_exhaustive()
    }
}

enum Change {
    Policy {
        session: Q<SessionId>,
        mode: Option<Mode>,
        default_profile: ProfileChange,
        add_rules: Vec<AllowRule>,
        remove_rules: Vec<RuleId>,
        approval_timeout: ApprovalTimeoutChange,
    },
}

impl FrozenRequest {
    fn intent(&self) -> Intent {
        let mutation = match &self.mutation {
            Change::Policy {
                session,
                mode,
                default_profile,
                add_rules,
                remove_rules,
                approval_timeout,
            } => Mutation::SetPolicy {
                session: *session,
                mode: *mode,
                default_profile: *default_profile,
                add_rules: add_rules.clone(),
                remove_rules: remove_rules.clone(),
                approval_timeout: *approval_timeout,
            },
        };
        Intent::MutateKeyed {
            mutation,
            key: self.key,
        }
    }

    pub(super) fn target(&self) -> Target {
        let Change::Policy { session, .. } = self.mutation;
        Target::Session(session)
    }
}

impl App {
    pub(super) fn wizard_submit(&mut self) {
        let Some(owner) = self.layers.wizard_id() else {
            return;
        };
        let Some(w) = self.layers.wizard_mut() else {
            return;
        };
        if w.submission.is_none() {
            w.submission = Some(Submission::new(owner, vec![Job::Policy]));
        }
        self.wizard_run();
    }

    pub(super) fn wizard_run(&mut self) {
        let Some(owner) = self.layers.wizard_id() else {
            return;
        };
        let Some(w) = self.layers.wizard() else {
            return;
        };
        if w.busy() {
            return;
        }
        let profile = self
            .wizard_profile(w)
            .as_ref()
            .and_then(ProfileChoice::profile);
        let Some(w) = self.layers.wizard_at(owner) else {
            return;
        };
        let Some((job, _)) = w.submission.as_ref().and_then(Submission::current) else {
            return;
        };
        let job = *job;
        let Some(submission) = w.submission.as_mut() else {
            return;
        };
        if submission.begin(&job) != Some(Purpose::Mutate) {
            return;
        }

        let sent = (|| {
            let master = w.master().ok_or(PhaseFailure::MissingConnection)?;
            if w.frozen.is_none() {
                let mutation = w.mutation(profile)?;
                let key = IdempotencyKey::random().map_err(|error| {
                    tracing::warn!(%error, "could not generate a submission key");
                    PhaseFailure::Request(
                        client_state::view::IntentFailure::EntropyUnavailable,
                        Recovery::Normal,
                    )
                })?;
                w.frozen = Some(FrozenRequest { mutation, key });
            }
            let request = w
                .frozen
                .as_ref()
                .ok_or(PhaseFailure::SubmissionUnavailable)?;
            let sink = self.sink.as_ref().ok_or(PhaseFailure::MissingConnection)?;
            let intent = request.intent();
            self.logo.watch.intent(&intent, std::time::Instant::now());
            let id = sink.submit(intent).map_err(|error| {
                tracing::warn!(%error, "form request could not be submitted");
                PhaseFailure::SubmissionUnavailable
            })?;
            Ok(Binding {
                owner,
                intent: Q::new(master, id),
            })
        })();
        if let Some(submission) = w.submission.as_mut() {
            match sent {
                Ok(binding) => {
                    submission.bind(&job, binding);
                }
                Err(failure) => {
                    submission.dispatch_failed(&job, failure);
                }
            }
        }
    }
}

impl Wizard {
    fn mutation(&self, profile: Option<ProfileId>) -> Result<Change, PhaseFailure> {
        let inputs = self.inputs();
        let approval_timeout = self
            .wait_change()
            .ok_or(PhaseFailure::SubmissionUnavailable)?;
        let approval_timeout = if self.wait_changed() {
            approval_timeout
        } else {
            ApprovalTimeoutChange::Keep
        };
        let before = self
            .draft
            .baseline()
            .profile
            .as_ref()
            .and_then(ProfileChoice::profile);
        let default_profile = match profile {
            Some(id) if Some(id) != before => ProfileChange::Set(id),
            _ => ProfileChange::Keep,
        };
        Ok(Change::Policy {
            session: self.session,
            mode: (inputs.mode != self.draft.baseline().mode).then_some(inputs.mode),
            default_profile,
            add_rules: self.rules_missing(),
            remove_rules: self.removals(),
            approval_timeout,
        })
    }
}
