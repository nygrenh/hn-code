//! Serial project and session mutations with exact replay of terminally ambiguous requests.
use crate::prelude::*;

use std::fmt;

use client_state::re_exports::{IdempotencyKey, MasterId, ProfileId, ProjectId, RuleId, SessionId};
use client_state::view::{
    AllowRule, ApprovalTimeoutChange, Intent, Mode, Mutation, ProfileChange, Q,
    SessionPolicyChoice, Target,
};

use crate::app::App;
use crate::form::{Binding, PhaseFailure, Purpose, Recovery, Submission};
use crate::projects::ProfileChoice;

use super::{Kind, Wizard};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Job {
    Register,
    Create,
    Policy,
}

impl Job {
    pub(super) const fn label(self, kind: Kind) -> &'static str {
        match (self, kind) {
            (Self::Register, _) => "Add the project",
            (Self::Create, _) => "Create the session",
            (Self::Policy, Kind::Settings(_)) => "Save the settings",
            (Self::Policy, _) => "Apply the permissions",
        }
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
    Register {
        master: MasterId,
        name: String,
        repo_path: String,
        default_branch: Option<String>,
    },
    Create {
        project: Q<ProjectId>,
        title: Option<String>,
        policy: SessionPolicyChoice,
    },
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
            Change::Register {
                master,
                name,
                repo_path,
                default_branch,
            } => Mutation::RegisterProject {
                master: *master,
                name: name.clone(),
                repo_path: repo_path.clone(),
                default_branch: default_branch.clone(),
            },
            Change::Create {
                project,
                title,
                policy,
            } => Mutation::CreateSession {
                project: *project,
                title: title.clone(),
                policy: Some(*policy),
            },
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
        match self.mutation {
            Change::Register { master, .. } => Target::Projects(master),
            Change::Create { project, .. } => Target::Project(project),
            Change::Policy { session, .. } => Target::Session(session),
        }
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
            let jobs = match w.kind {
                Kind::Project => vec![Job::Register],
                Kind::Session if w.policy_changes() => vec![Job::Create, Job::Policy],
                Kind::Session => vec![Job::Create],
                Kind::Settings(_) => vec![Job::Policy],
            };
            w.submission = Some(Submission::new(owner, jobs));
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
                let mutation = w.mutation(job, master, profile)?;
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
            let id = sink.submit(request.intent()).map_err(|error| {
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
    fn mutation(
        &self,
        job: Job,
        master: MasterId,
        profile: Option<ProfileId>,
    ) -> Result<Change, PhaseFailure> {
        let inputs = self.inputs();
        let title = inputs.title.trim();
        Ok(match job {
            Job::Register => Change::Register {
                master,
                name: self.name_shown().trim().into(),
                repo_path: inputs.folder.trim().into(),
                default_branch: (!inputs.branch.trim().is_empty())
                    .then(|| inputs.branch.trim().into()),
            },
            Job::Create => Change::Create {
                project: inputs.project.ok_or(PhaseFailure::SubmissionUnavailable)?,
                title: (!title.is_empty()).then(|| title.to_owned()),
                policy: SessionPolicyChoice {
                    mode: inputs.mode,
                    default_profile: profile,
                },
            },
            Job::Policy => {
                let approval_timeout = self
                    .wait_change()
                    .ok_or(PhaseFailure::SubmissionUnavailable)?;
                let approval_timeout =
                    if matches!(self.kind, Kind::Settings(_)) && !self.wait_changed() {
                        ApprovalTimeoutChange::Keep
                    } else {
                        approval_timeout
                    };
                let (session, mode, default_profile) = if let Kind::Settings(session) = self.kind {
                    let before = self
                        .draft
                        .baseline()
                        .profile
                        .as_ref()
                        .and_then(ProfileChoice::profile);
                    let change = match profile {
                        Some(id) if Some(id) != before => ProfileChange::Set(id),
                        _ => ProfileChange::Keep,
                    };
                    (
                        session,
                        (inputs.mode != self.draft.baseline().mode).then_some(inputs.mode),
                        change,
                    )
                } else {
                    (
                        self.created.ok_or(PhaseFailure::SubmissionUnavailable)?,
                        None,
                        ProfileChange::Keep,
                    )
                };
                Change::Policy {
                    session,
                    mode,
                    default_profile,
                    add_rules: self.rules_missing(),
                    remove_rules: self.removals(),
                    approval_timeout,
                }
            }
        })
    }
}
