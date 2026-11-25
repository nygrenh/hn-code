//! Wizard actions and exactly matched mutation outcomes.
use crate::prelude::*;

use super::{Kind, Step, Wizard, WizardMsg};
use crate::app::App;
use client_state::view::{
    ClientEvent, Intent, IntentReply, IntentStatus, MasterPhase, Mutation, ProfileChange,
    SessionPolicyChoice,
};

impl App {
    pub(super) fn wizard_valid(&mut self) -> bool {
        let Some(w) = self.catalog.wizard.as_mut() else {
            return false;
        };
        let ready = self
            .model
            .masters
            .iter()
            .any(|m| Some(m.id) == w.master && matches!(m.phase, MasterPhase::Ready));
        let offered = w.master.and_then(|m| self.catalog.offers.get(&m));
        let profile = w
            .profile
            .as_ref()
            .and_then(super::super::ProfileChoice::profile);
        let profile_ok = (matches!(w.kind, Kind::Settings(_)) && profile.is_none())
            || profile.is_some_and(|id| {
                offered.is_some_and(|o| o.profiles.iter().any(|p| *p.id.id() == id))
            });
        let mode_ok = offered.is_some_and(|o| o.modes.contains(&w.mode));
        let project_ok = match w.kind {
            Kind::Project if w.project.is_none() => {
                !w.name.trim().is_empty() && !w.path.trim().is_empty()
            }
            Kind::Project | Kind::Session => w.project.is_some_and(|id| {
                self.model
                    .list
                    .projects
                    .iter()
                    .any(|p| p.id == id && !p.archived)
            }),
            Kind::Settings(session) => self.model.row(session).is_some_and(|row| !row.archived),
        };
        if !(ready && profile_ok && mode_ok && project_ok && w.timeout_change().is_some()) {
            w.note = Some("Choose an available project, named model and mode on a connected master. Timeout must be blank (keep), unlimited, or 30–86400 seconds".into());
            return false;
        }
        true
    }

    pub(super) fn wizard_submit(&mut self) {
        if self
            .catalog
            .wizard
            .as_ref()
            .is_none_or(|w| w.step != Step::Review || w.pending.is_some() || w.uncertain)
            || !self.wizard_valid()
        {
            return;
        }
        let Some(w) = self.catalog.wizard.as_ref() else {
            return;
        };
        let Some(master) = w.master else {
            return;
        };
        let profile = w
            .profile
            .as_ref()
            .and_then(super::super::ProfileChoice::profile);
        let Some(timeout) = w.timeout_change() else {
            return;
        };
        if matches!(w.kind, Kind::Settings(_))
            && w.mode == w.original_mode
            && profile
                == w.original_profile
                    .as_ref()
                    .and_then(super::super::ProfileChoice::profile)
            && timeout == client_state::view::ApprovalTimeoutChange::Keep
        {
            if let Some(w) = self.catalog.wizard.as_mut() {
                w.note = Some("No settings changed. Go Back to edit, or Cancel".into());
            }
            return;
        }
        let mutation = match w.kind {
            Kind::Project if w.project.is_none() => Mutation::RegisterProject {
                master,
                name: w.name.trim().into(),
                repo_path: w.path.trim().into(),
                default_branch: (!w.branch.trim().is_empty()).then(|| w.branch.trim().into()),
            },
            Kind::Project | Kind::Session => {
                let Some(project) = w.project else {
                    return;
                };
                Mutation::CreateSession {
                    project,
                    title: None,
                    policy: Some(SessionPolicyChoice {
                        mode: w.mode,
                        default_profile: profile,
                    }),
                }
            }
            Kind::Settings(session) => Mutation::SetPolicy {
                session,
                mode: (w.mode != w.original_mode).then_some(w.mode),
                default_profile: if w
                    .profile
                    .as_ref()
                    .and_then(super::super::ProfileChoice::profile)
                    == w.original_profile
                        .as_ref()
                        .and_then(super::super::ProfileChoice::profile)
                {
                    ProfileChange::Keep
                } else {
                    profile.map_or(ProfileChange::Keep, ProfileChange::Set)
                },
                add_rules: Vec::new(),
                remove_rules: Vec::new(),
                approval_timeout: timeout,
            },
        };
        let result = self
            .sink
            .as_ref()
            .map(|sink| sink.submit(Intent::Mutate(mutation)));
        if let Some(w) = self.catalog.wizard.as_mut() {
            match result {
                Some(Ok(id)) => {
                    w.pending = Some(id);
                    w.note = Some("Waiting for the master…".into());
                }
                Some(Err(error)) => w.note = Some(format!("Not sent: {error}")),
                None => w.note = Some("The client is not running".into()),
            }
        }
    }
}
