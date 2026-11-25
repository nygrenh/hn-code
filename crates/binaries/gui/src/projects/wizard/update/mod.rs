//! Wizard actions and exactly matched mutation outcomes.
use crate::prelude::*;

use super::{Kind, Step, Wizard, WizardMsg};
use crate::app::App;
use client_state::view::{
    ClientEvent, Intent, IntentReply, IntentStatus, MasterPhase, Mutation, ProfileChange,
    SessionPolicyChoice,
};

impl App {
    pub(crate) fn wizard_update(&mut self, message: WizardMsg) {
        if let WizardMsg::Open(kind) = message {
            if self.catalog.wizard.is_some() {
                return;
            }
            let master = match kind {
                Kind::Settings(session) => Some(session.master()),
                _ => self
                    .model
                    .masters
                    .iter()
                    .find(|m| matches!(m.phase, MasterPhase::Ready))
                    .map(|m| m.id),
            };
            let mut wizard = Wizard::new(kind, master);
            wizard.profile = master
                .and_then(|m| self.catalog.offers.get(&m))
                .filter(|o| o.profiles.len() == 1)
                .and_then(|o| o.profiles.first())
                .map(|p| super::super::ProfileChoice::Profile(*p.id.id(), p.name.clone()));
            if let Kind::Settings(session) = kind {
                if let Some(view) = self.model.transcript(session) {
                    wizard.mode = view.mode;
                    wizard.profile = self
                        .catalog
                        .offers
                        .get(&session.master())
                        .and_then(|offers| {
                            offers
                                .profiles
                                .iter()
                                .find(|p| Some(*p.id.id()) == view.default_profile)
                        })
                        .map(|p| super::super::ProfileChoice::Profile(*p.id.id(), p.name.clone()));
                } else {
                    self.notice = Some(
                        "Open the session and wait for its policy before changing settings".into(),
                    );
                    return;
                }
            }
            wizard.original_mode = wizard.mode;
            wizard.original_profile = wizard.profile.clone();
            self.catalog.wizard = Some(wizard);
            return;
        }
        let Some(w) = self.catalog.wizard.as_mut() else {
            return;
        };
        // A committed request cannot be cancelled by closing a form. Keep its
        // outcome and partial-project recovery visible until it settles.
        if w.pending.is_some() {
            return;
        }
        if w.step == Step::Review
            && !matches!(
                message,
                WizardMsg::Close | WizardMsg::Back | WizardMsg::Confirm
            )
        {
            return;
        }
        match message {
            WizardMsg::Close => {
                if w.kind == Kind::Project && w.project.is_some() {
                    self.notice = Some(
                        "Project remains registered. Use New session on that project to continue"
                            .into(),
                    );
                }
                self.catalog.wizard = None;
            }
            WizardMsg::Master(choice) if w.project.is_none() => {
                w.master = Some(choice.0);
                w.profile = self
                    .catalog
                    .offers
                    .get(&choice.0)
                    .filter(|o| o.profiles.len() == 1)
                    .and_then(|o| o.profiles.first())
                    .map(|p| super::super::ProfileChoice::Profile(*p.id.id(), p.name.clone()));
            }
            WizardMsg::Project(project) if w.kind == Kind::Session => {
                w.master = Some(project.master());
                w.project = Some(project);
                w.profile = self
                    .catalog
                    .offers
                    .get(&project.master())
                    .filter(|o| o.profiles.len() == 1)
                    .and_then(|o| o.profiles.first())
                    .map(|p| super::super::ProfileChoice::Profile(*p.id.id(), p.name.clone()));
            }
            WizardMsg::Name(value) => w.name = value,
            WizardMsg::Path(value) => w.path = value,
            WizardMsg::Branch(value) => w.branch = value,
            WizardMsg::Profile(value) => w.profile = Some(value),
            WizardMsg::Mode(value) => w.mode = value,
            WizardMsg::Timeout(value) => w.timeout = value,
            WizardMsg::Back => {
                w.step = if w.step == Step::Review {
                    Step::Options
                } else if !matches!(w.kind, Kind::Settings(_)) {
                    Step::Project
                } else {
                    Step::Options
                };
                w.note = None;
            }
            WizardMsg::Next => {
                w.note = None;
                if w.step == Step::Project {
                    let valid = if w.kind == Kind::Project {
                        w.master.is_some() && !w.name.trim().is_empty() && !w.path.trim().is_empty()
                    } else {
                        w.project.is_some()
                    };
                    if valid {
                        w.step = Step::Options;
                    } else {
                        w.note = Some(
                            "Choose a project, or enter its name, master and repository path"
                                .into(),
                        );
                    }
                } else if self.wizard_valid()
                    && let Some(w) = &mut self.catalog.wizard
                {
                    w.step = Step::Review;
                }
            }
            WizardMsg::Confirm => self.wizard_submit(),
            _ => {}
        }
    }
}
