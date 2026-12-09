//! The submission: phases sent one at a time, resumed at the failed one.
use crate::prelude::*;

use client_state::view::{
    ConflictResolution, IncludeArchived, Intent, IntentReply, IntentStatus, Mutation,
    ProfileChange, ReadRequest, SessionPolicyChoice,
};

use crate::app::App;
use crate::projects::ProfileChoice;
use crate::wizard::{PhaseFailure, Recovery};
use crate::wizard::{PhaseState, Submission};

use super::{Kind, Wait, Wizard};

/// One request of a submission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Job {
    /// Add the project.
    Register,
    /// Create the session.
    Create,
    /// Apply permissions, or the changed settings.
    Policy,
}

impl Job {
    const fn label(self, kind: Kind) -> &'static str {
        match (self, kind) {
            (Self::Register, _) => "Add the project",
            (Self::Create, _) => "Create the session",
            (Self::Policy, Kind::Settings(_)) => "Save the settings",
            (Self::Policy, _) => "Apply the permissions",
        }
    }
}

impl Wizard {
    /// The phase waiting on the master, if any.
    pub(crate) fn running(&self) -> Option<usize> {
        use crate::wizard::PhaseState::Running;
        self.flow
            .submission
            .phases()
            .iter()
            .position(|p| p.state == Running)
    }
}

impl App {
    /// Starts the submission of the review's choices.
    pub(super) fn wizard_submit(&mut self) {
        let Some(w) = self.layers.wizard() else {
            return;
        };
        if w.busy() || self.wizard_blocked(w).is_some() {
            return;
        }
        let adds = self.wizard_adding(w) && w.registered.is_none();
        let mut jobs = Vec::new();
        match w.kind {
            Kind::Project => jobs.push(Job::Register),
            Kind::Session => {
                if adds {
                    jobs.push(Job::Register);
                }
                jobs.push(Job::Create);
                if w.policy_changes() {
                    jobs.push(Job::Policy);
                }
            }
            Kind::Settings(_) => jobs.push(Job::Policy),
        }
        let known = w.project.map_or_else(Vec::new, |project| {
            self.model
                .list
                .sessions
                .iter()
                .filter(|s| s.id.master() == project.master() && s.project == *project.id())
                .map(|s| s.id)
                .collect()
        });
        let Some(w) = self.layers.wizard_mut() else {
            return;
        };
        let labels: Vec<&str> = jobs.iter().map(|job| job.label(w.kind)).collect();
        w.flow.submission.start(&labels);
        w.jobs = jobs;
        w.known_sessions = known;
        w.uncertain = false;
        self.wizard_run(0);
    }

    /// Sends phase `index`, or adopts what an unsure earlier attempt made.
    pub(crate) fn wizard_run(&mut self, index: usize) {
        let Some(job) = self
            .layers
            .wizard()
            .and_then(|w| w.jobs.get(index).copied())
        else {
            return;
        };
        if self
            .layers
            .wizard()
            .is_some_and(|w| w.uncertain && !w.conflict)
        {
            return self.wizard_look(index, job);
        }
        self.wizard_send(index, job);
    }

    /// Sends the request of phase `index`.
    fn wizard_send(&mut self, index: usize, job: Job) {
        let intent = match self.wizard_intent(job) {
            Ok(intent) => intent,
            Err(cause) => return self.wizard_phase_failed(index, cause),
        };
        let held = self.layers.wizard().is_some_and(|w| w.conflict);
        let result = self.sink.as_ref().map(|sink| sink.submit(intent));
        let Some(w) = self.layers.wizard_mut() else {
            return;
        };
        match result {
            // The rebased change keeps its id.
            Some(Ok(_)) if held => w.conflict = false,
            Some(Ok(id)) => w.pending = Some(id),
            Some(Err(error)) => {
                tracing::warn!(%error, "wizard request could not be submitted");
                self.wizard_phase_failed(index, PhaseFailure::SubmissionUnavailable);
            }
            None => {
                self.wizard_phase_failed(index, PhaseFailure::MissingConnection);
            }
        }
    }

    /// The request of `job`. A held conflict is rebased instead.
    fn wizard_intent(&mut self, job: Job) -> Result<Intent, PhaseFailure> {
        let profile = self
            .layers
            .wizard()
            .and_then(|w| self.wizard_profile(w))
            .as_ref()
            .and_then(ProfileChoice::profile);
        let w = self
            .layers
            .wizard_mut()
            .ok_or(PhaseFailure::InvalidDraft("The wizard is closed"))?;
        if w.conflict
            && let (Some(master), Some(intent)) = (w.master, w.pending)
        {
            return Ok(Intent::ResolveConflict {
                master,
                intent,
                resolution: ConflictResolution::Rebase,
            });
        }
        let Some(master) = w.master else {
            return Err(PhaseFailure::MissingConnection);
        };
        let title = w.title.trim();
        Ok(Intent::Mutate(match job {
            Job::Register => Mutation::RegisterProject {
                master,
                name: w.name_shown().trim().into(),
                repo_path: w.folder.trim().into(),
                default_branch: (!w.branch.trim().is_empty()).then(|| w.branch.trim().into()),
            },
            Job::Create => Mutation::CreateSession {
                project: w
                    .project
                    .ok_or(PhaseFailure::InvalidDraft("Choose a project first"))?,
                title: (!title.is_empty()).then(|| title.to_owned()),
                policy: Some(SessionPolicyChoice {
                    mode: w.mode,
                    default_profile: profile,
                }),
            },
            Job::Policy => {
                let wait = w.wait_change().ok_or(PhaseFailure::InvalidDraft(
                    "Enter a wait between 30 and 86400 seconds",
                ))?;
                let (session, mode, default_profile) = match w.kind {
                    Kind::Settings(session) => {
                        let before = w.original_profile.as_ref().and_then(ProfileChoice::profile);
                        let change = match profile {
                            Some(id) if Some(id) != before => ProfileChange::Set(id),
                            _ => ProfileChange::Keep,
                        };
                        (
                            session,
                            (w.mode != w.original_mode).then_some(w.mode),
                            change,
                        )
                    }
                    _ => (
                        w.created
                            .ok_or(PhaseFailure::InvalidDraft("The session does not exist yet"))?,
                        None,
                        ProfileChange::Keep,
                    ),
                };
                Mutation::SetPolicy {
                    session,
                    mode,
                    default_profile,
                    add_rules: w.rules_missing(),
                    remove_rules: w.removals(),
                    approval_timeout: wait,
                }
            }
        }))
    }

    /// Reads what an attempt with an unknown outcome may have made, and waits
    /// for the answer before anything is sent again.
    fn wizard_look(&mut self, index: usize, job: Job) {
        let Some(w) = self.layers.wizard() else {
            return;
        };
        let (master, kind) = (w.master, w.kind);
        let session = match kind {
            Kind::Settings(session) => Some(session),
            _ => w.created,
        };
        let read = match (job, master) {
            (Job::Register, Some(master)) => Some(ReadRequest::ListProjects {
                master,
                include_archived: IncludeArchived::No,
            }),
            (Job::Create, Some(_)) => w.project.map(|project| ReadRequest::ListSessions {
                master: project.master(),
                project: Some(*project.id()),
                include_archived: IncludeArchived::No,
                after: None,
                limit: 200,
            }),
            (Job::Policy, _) => session.map(ReadRequest::GetSession),
            _ => None,
        };
        let sent = read.and_then(|read| self.sink.as_ref().map(|s| s.submit(Intent::Read(read))));
        let Some(Ok(id)) = sent else {
            return self.wizard_phase_failed(index, PhaseFailure::CheckUnavailable);
        };
        if let Some(w) = self.layers.wizard_mut() {
            w.looking = Some(id);
        }
        self.wizard_label(index, Some("Checking whether it was made…"));
    }

    /// Shows `text` on phase `index`, or its usual name.
    fn wizard_label(&mut self, index: usize, text: Option<&str>) {
        let Some(w) = self.layers.wizard_mut() else {
            return;
        };
        let name = w.jobs.get(index).map(|job| job.label(w.kind));
        if let Submission::Running(phases) = &mut w.flow.submission
            && let Some(phase) = phases.get_mut(index)
            && let Some(label) = text.or(name)
        {
            phase.label = label.to_owned();
        }
    }

    /// The read of [`Self::wizard_look`] answered: adopt what exists, or send.
    pub(super) fn wizard_looked(&mut self, status: &IntentStatus) {
        let Some(w) = self.layers.wizard_mut() else {
            return;
        };
        let (Some(index), Some(job)) = (
            w.running(),
            w.running().and_then(|i| w.jobs.get(i).copied()),
        ) else {
            return;
        };
        match status {
            IntentStatus::Completed(reply) => {
                w.looking = None;
                w.uncertain = false;
                if self.wizard_adopt(index, job, reply) {
                    self.wizard_label(index, None);
                    self.wizard_phase_done(index);
                } else {
                    self.wizard_label(index, None);
                    self.wizard_send(index, job);
                }
            }
            IntentStatus::Failed(failure) => {
                w.looking = None;
                self.wizard_label(index, None);
                self.wizard_phase_failed(
                    index,
                    PhaseFailure::Request(failure.clone(), Recovery::RetryVerification),
                );
            }
            IntentStatus::Queued | IntentStatus::Uncertain | IntentStatus::Conflict(_) => {}
        }
    }

    /// Takes over what the read found; true when the phase needs no request.
    fn wizard_adopt(&mut self, _index: usize, job: Job, reply: &IntentReply) -> bool {
        let Some(w) = self.layers.wizard_mut() else {
            return false;
        };
        match (job, reply) {
            (Job::Register, IntentReply::Projects(list)) => {
                let found = list.iter().find(|p| {
                    Some(p.id.master()) == w.master && !p.archived && p.repo_path == w.folder.trim()
                });
                found.is_some_and(|p| {
                    w.project = Some(p.id);
                    w.registered = Some(p.id);
                    true
                })
            }
            (Job::Create, IntentReply::Sessions { rows, .. }) => {
                let found = rows.iter().find(|s| !w.known_sessions.contains(&s.id));
                found.is_some_and(|s| {
                    w.created = Some(s.id);
                    true
                })
            }
            (Job::Policy, IntentReply::SessionDetail(detail)) => {
                w.existing = Some(detail.allow_rules.clone());
                !matches!(w.kind, Kind::Settings(_))
                    && w.rules_missing().is_empty()
                    && w.wait == Wait::Keep
            }
            _ => false,
        }
    }

    /// Marks phase `index` done and starts the next one.
    pub(crate) fn wizard_phase_done(&mut self, index: usize) {
        let Some(w) = self.layers.wizard_mut() else {
            return;
        };
        w.pending = None;
        w.conflict = false;
        w.uncertain = false;
        w.flow.submission.set(index, PhaseState::Done);
        if let Some(next) = w.running() {
            self.wizard_run(next);
        }
    }

    /// Marks phase `index` failed with text a person can read.
    pub(crate) fn wizard_phase_failed(&mut self, index: usize, cause: PhaseFailure) {
        if let Some(w) = self.layers.wizard_mut() {
            w.pending = None;
            w.flow.submission.set(index, PhaseState::Failed(cause));
        }
    }
}
