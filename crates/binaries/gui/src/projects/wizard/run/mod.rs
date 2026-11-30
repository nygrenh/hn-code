//! The submission: phases sent one at a time, resumed at the failed one.
use crate::prelude::*;

use client_state::view::{
    ConflictResolution, Intent, Mutation, ProfileChange, SessionPolicyChoice,
};

use crate::app::App;
use crate::errors::with_reason;
use crate::projects::ProfileChoice;
use crate::wizard::PhaseState;

use super::{Kind, Wizard};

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
        let Some(w) = self.catalog.wizard.as_ref() else {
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
        let Some(w) = self.catalog.wizard.as_mut() else {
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
            .catalog
            .wizard
            .as_ref()
            .and_then(|w| w.jobs.get(index).copied())
        else {
            return;
        };
        if self.wizard_adopt(job) {
            self.wizard_phase_done(index);
            return;
        }
        let intent = match self.wizard_intent(job) {
            Ok(intent) => intent,
            Err(text) => return self.wizard_phase_failed(index, text),
        };
        let held = self.catalog.wizard.as_ref().is_some_and(|w| w.conflict);
        let result = self.sink.as_ref().map(|sink| sink.submit(intent));
        let Some(w) = self.catalog.wizard.as_mut() else {
            return;
        };
        match result {
            // The rebased change keeps its id.
            Some(Ok(_)) if held => w.conflict = false,
            Some(Ok(id)) => w.pending = Some(id),
            Some(Err(error)) => {
                let text = with_reason("Tau could not send the request", &error.to_string());
                self.wizard_phase_failed(index, text);
            }
            None => {
                let text = "Tau is still starting. Try again in a moment.".to_owned();
                self.wizard_phase_failed(index, text);
            }
        }
    }

    /// The request of `job`. A held conflict is rebased instead.
    fn wizard_intent(&mut self, job: Job) -> Result<Intent, String> {
        let profile = self
            .catalog
            .wizard
            .as_ref()
            .and_then(|w| self.wizard_profile(w))
            .as_ref()
            .and_then(ProfileChoice::profile);
        let w = self.catalog.wizard.as_mut().ok_or("The wizard is closed")?;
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
            return Err("Connect a master first".into());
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
                project: w.project.ok_or("Choose a project first")?,
                title: (!title.is_empty()).then(|| title.to_owned()),
                policy: Some(SessionPolicyChoice {
                    mode: w.mode,
                    default_profile: profile,
                }),
            },
            Job::Policy => {
                let wait = w
                    .wait_change()
                    .ok_or("Enter a wait between 30 and 86400 seconds")?;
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
                        w.created.ok_or("The session does not exist yet")?,
                        None,
                        ProfileChange::Keep,
                    ),
                };
                Mutation::SetPolicy {
                    session,
                    mode,
                    default_profile,
                    add_rules: w.rules_chosen(),
                    remove_rules: Vec::new(),
                    approval_timeout: wait,
                }
            }
        }))
    }

    /// Takes over what an attempt with an unknown outcome already made.
    fn wizard_adopt(&mut self, job: Job) -> bool {
        let Some(w) = self.catalog.wizard.as_ref().filter(|w| w.uncertain) else {
            return false;
        };
        let list = &self.model.list;
        let project = match job {
            Job::Register => list
                .projects
                .iter()
                .find(|p| {
                    Some(p.id.master()) == w.master && !p.archived && p.repo_path == w.folder.trim()
                })
                .map(|p| p.id),
            _ => None,
        };
        let session = match (job, w.project) {
            (Job::Create, Some(project)) => list
                .sessions
                .iter()
                .find(|s| {
                    s.id.master() == project.master()
                        && s.project == *project.id()
                        && !w.known_sessions.contains(&s.id)
                })
                .map(|s| s.id),
            _ => None,
        };
        let Some(w) = self.catalog.wizard.as_mut() else {
            return false;
        };
        if let Some(project) = project {
            w.project = Some(project);
            w.registered = Some(project);
        }
        if let Some(session) = session {
            w.created = Some(session);
        }
        let found = project.is_some() || session.is_some();
        if found {
            w.uncertain = false;
        }
        found
    }

    /// Marks phase `index` done and starts the next one.
    pub(crate) fn wizard_phase_done(&mut self, index: usize) {
        let Some(w) = self.catalog.wizard.as_mut() else {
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
    pub(crate) fn wizard_phase_failed(&mut self, index: usize, text: String) {
        if let Some(w) = self.catalog.wizard.as_mut() {
            w.pending = None;
            w.flow.submission.set(index, PhaseState::Failed(text));
        }
    }
}
